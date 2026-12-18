use std::io::{BufWriter, Seek, Write};

use anyhow::{Result, bail, ensure};
use rusqlite::params;
use serde_json::json;

use super::stream::{visit_export_messages, write_array_item};
use super::{ExportMessage, ExportTransform, Shaper};
use crate::db::remote_store::digest;
use crate::db::store::Store;
use crate::project_scope::{SelectorForm, classify_selector};

const FIELDS: &str = "metadata,messages,events-hot";

#[derive(Clone, Copy)]
pub(crate) enum ChangeFields {
    Conversation,
    Session { filter: bool },
}

impl ChangeFields {
    pub(crate) fn parse(include: Option<&str>, filter: bool) -> Result<Self> {
        match include {
            None if !filter => Ok(Self::Conversation),
            Some(fields) if fields == FIELDS => Ok(Self::Session { filter }),
            _ => bail!("For session changes, use --include {FIELDS}."),
        }
    }
}

fn position(cursor: &str, stream: &str, high: i64) -> Result<i64> {
    if cursor == "0" {
        return Ok(0);
    }
    let Some((id, sequence)) = cursor.split_once('.') else {
        bail!("Invalid change cursor. Use 0 or the cursor from a complete change page.");
    };
    ensure!(
        id == stream,
        "The change cursor belongs to another index or selection. Reconcile your copies before a new import."
    );
    let Ok(revision) = sequence.parse::<i64>() else {
        bail!("Invalid revision in the change cursor.");
    };
    ensure!(
        revision >= 0 && sequence == revision.to_string(),
        "Invalid revision in the change cursor."
    );
    ensure!(
        revision <= high,
        "The index is behind the change cursor. Reconcile your copies before a new import."
    );
    Ok(revision)
}

pub(crate) fn write_changes(
    store: &Store,
    mut writer: impl Write,
    project: &str,
    source: Option<&str>,
    cursor: &str,
    limit: usize,
    fields: ChangeFields,
) -> Result<()> {
    let remote = match classify_selector(project) {
        SelectorForm::Global => None,
        SelectorForm::Repository(repo) => Some(repo.remote),
        _ => bail!("For --changes, set --project to a remote URL or all."),
    };
    let mut sources =
        crate::query::resolve_source_filter(source, &crate::adapters::source_labels())?;
    if let Some(ids) = &mut sources {
        ids.sort();
    }
    let snapshot = store.conn.unchecked_transaction()?;
    let (generation, high): (String, i64) = snapshot.query_row(
        "SELECT generation, value FROM export_index, local_counters WHERE name = 'mutation_seq'",
        [],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    let mut scope = json!({
        "record_type":"scope", "protocol_version":crate::PROTOCOL_VERSION,
        "changes_version":1, "remote":remote, "sources":sources,
    });
    let stream = match fields {
        ChangeFields::Conversation => {
            digest(&serde_json::to_vec(&(1, generation, &remote, &sources))?)
        }
        ChangeFields::Session { filter } => {
            scope["changes_version"] = json!(2);
            scope["index_id"] = json!(generation);
            scope["include"] = json!(FIELDS);
            scope["filter_event_files_to_project"] = json!(filter);
            digest(&serde_json::to_vec(&(2, generation, &remote, &sources, FIELDS, filter))?)
        }
    };
    let after = position(cursor, &stream, high)?;
    let mut spool = BufWriter::new(tempfile::tempfile()?);
    let mut last = after;
    let mut count = 0u64;
    {
        let mut stmt = snapshot.prepare(
            "SELECT mutation_seq AS revision, id, recall_sha256(json_array(source, source_id)),
                    CASE WHEN team_retracted THEN 'retract' ELSE 'upsert' END,
                    source, directory, thread_role, title
             FROM sessions
             WHERE mutation_seq > ?1 AND (?2 IS NULL OR repo_remote = ?2)
               AND (?3 IS NULL OR source IN (SELECT value FROM json_each(?3)))
             UNION ALL
             SELECT revision, copy_id, stable_id, 'delete', NULL, NULL, NULL, NULL
             FROM export_removals
             WHERE revision > ?1
               AND ((?2 IS NULL AND NOT scope_only) OR (?2 IS NOT NULL AND remote_hash = recall_sha256(?2)))
               AND (?3 IS NULL OR source_hash IN (SELECT recall_sha256(value) FROM json_each(?3)))
             ORDER BY revision LIMIT ?4",
        )?;
        let mut rows = stmt.query(params![
            after,
            remote,
            sources.as_ref().map(serde_json::to_string).transpose()?,
            if limit == 0 { -1 } else { i64::try_from(limit)? }
        ])?;
        while let Some(row) = rows.next()? {
            let revision: i64 = row.get(0)?;
            ensure!(revision > last && revision <= high, "Invalid change order in the index.");
            write_change(store, &mut spool, row, revision, fields)?;
            last = revision;
            count += 1;
        }
    }
    spool.flush()?;
    snapshot.commit()?;
    let mut file = spool.into_inner()?;
    file.rewind()?;
    scope["stream_id"] = json!(stream);
    scope["after"] = json!(after.to_string());
    writeln!(writer, "{scope}")?;
    std::io::copy(&mut file, &mut writer)?;
    writeln!(
        writer,
        "{}",
        json!({
            "record_type":"cursor", "cursor":format!("{stream}.{last}"), "count":count,
        })
    )?;
    Ok(())
}

fn write_change(
    store: &Store,
    writer: &mut impl Write,
    row: &rusqlite::Row<'_>,
    revision: i64,
    fields: ChangeFields,
) -> Result<()> {
    let id: String = row.get(1)?;
    let action: String = row.get(3)?;
    write!(
        writer,
        "{{\"record_type\":{},\"revision\":\"{revision}\",\"copy_id\":{},\"stable_id\":{}",
        json!(action),
        json!(id),
        json!(row.get::<_, String>(2)?)
    )?;
    if action != "upsert" {
        writeln!(writer, "}}")?;
        return Ok(());
    }
    if let ChangeFields::Session { filter } = fields {
        let session = store
            .get_session_by_id(&id)?
            .ok_or_else(|| anyhow::anyhow!("Missing session in the change page."))?;
        let prior_removal: bool = store.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM export_removals WHERE copy_id=?1)",
            [&id],
            |r| r.get(0),
        )?;
        write!(
            writer,
            ",\"prior_removal\":{prior_removal},\"schema_version\":{}",
            super::RECORD_SCHEMA_VERSION
        )?;
        return super::write_streamed_session(
            store,
            writer,
            session,
            super::ExportIncludes {
                messages: true,
                events: true,
                usage: false,
                usage_ownership: false,
            },
            &Default::default(),
            false,
            ExportTransform {
                strip_host_paths: true,
                redact_secrets: true,
                change_page: true,
                events_hot: true,
                filter_event_files_to_project: filter,
                ..Default::default()
            },
        );
    }
    let directory: Option<String> = row.get(5)?;
    let shaper = Shaper::new(
        ExportTransform { strip_host_paths: true, redact_secrets: true, ..Default::default() },
        directory.as_deref(),
    );
    let mut title: String = row.get(7)?;
    shaper.text(&mut title);
    write!(
        writer,
        ",\"title\":{},\"source\":{},\"thread_role\":{},\"messages\":[",
        json!(title),
        json!(row.get::<_, String>(4)?),
        json!(row.get::<_, Option<String>>(6)?)
    )?;
    let mut first = true;
    visit_export_messages(store, &id, |message| {
        let mut message = ExportMessage::from(message);
        shaper.text(&mut message.content);
        write_array_item(writer, &message, &mut first)
    })?;
    writer.write_all(b"]}\n")?;
    Ok(())
}
