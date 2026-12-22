use super::*;
use crate::session::related::RelatedSessionGraph;

#[derive(serde::Serialize)]
struct TopologyChildSummary {
    id: String,
    source: String,
    source_id: String,
    relation: &'static str,
    title: String,
    message_count: u32,
    started_at: i64,
}

#[derive(serde::Serialize)]
struct RelatedSessionJson {
    id: String,
    source: String,
    source_id: String,
    parent_id: String,
    depth: usize,
    relation: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    via: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    role_label: Option<String>,
    title: String,
    message_count: u32,
    started_at: i64,
}

pub(super) fn cmd_session_show_event_evidence(
    selector: &SessionSelector,
    event_ref: &str,
    part: crate::event_evidence::EvidencePart,
    cursor: Option<&str>,
    max_bytes: Option<u32>,
    format: SessionDetailFormat,
) -> Result<()> {
    let store = Store::open_for_read()?;
    let sources = adapters::source_labels();
    let session = resolve_session_ref(&store, &sources, selector)?;
    let max_bytes = max_bytes.map(|n| usize::try_from(n).unwrap_or(usize::MAX));
    let page =
        crate::event_evidence::read(&store, &session.id, event_ref, part, cursor, max_bytes)?;
    let mut value = serde_json::to_value(&page)?;
    match format {
        SessionDetailFormat::Json | SessionDetailFormat::Jsonl => {
            value["protocol_version"] = crate::PROTOCOL_VERSION.into();
            let output = if matches!(format, SessionDetailFormat::Json) {
                serde_json::to_string_pretty(&value)?
            } else {
                serde_json::to_string(&value)?
            };
            println!("{output}");
        }
        SessionDetailFormat::Text => {
            println!("{}", value["data"].as_str().unwrap_or_default());
            if let Some(next_cursor) = value["next_cursor"].as_str() {
                eprintln!("Continue with --cursor '{}'.", next_cursor.replace('\'', "'\\''"));
            }
        }
    }
    Ok(())
}

#[expect(clippy::too_many_arguments, reason = "Keep the existing command arguments together")]
pub(super) fn cmd_session_show(
    local_only: bool,
    selector: &SessionSelector,
    messages_flag: bool,
    include: Option<&str>,
    window: &MessageWindow,
    max_chars: Option<u32>,
    cursor: Option<&str>,
    role: SessionRoleFilter,
    format: SessionDetailFormat,
) -> Result<()> {
    let store = Store::open_for_read()?;
    let sources = adapters::source_labels();
    let session = match resolve_session_ref(&store, &sources, selector) {
        Ok(session) => session,
        Err(error) if local_only => return Err(error),
        Err(error) => {
            return show_team_session(
                selector,
                error,
                messages_flag,
                include,
                window,
                role,
                format,
            );
        }
    };
    let includes = parse_session_includes(include, messages_flag, format)?;
    let revisions = store.revision_summaries(&session.id)?;
    window.validate()?;
    let paging = window.around_seq.is_some() || max_chars.is_some() || cursor.is_some();
    anyhow::ensure!(
        !(window.is_selected() || paging) || includes.messages,
        "message selection requires --messages or --include messages"
    );
    let role = match role {
        SessionRoleFilter::All => None,
        SessionRoleFilter::User => Some("user"),
        SessionRoleFilter::Assistant => Some("assistant"),
    };
    let (messages, next_cursor, first_message_byte_offset) = if paging {
        let page = store.read_message_page(
            &session.id,
            &MessageRead {
                window,
                role,
                max_messages: 1000,
                max_chars: crate::db::message_store::message_page_max_chars(
                    cursor, max_chars, 32_000,
                )?,
                max_rendered_bytes: None,
                cursor,
            },
        )?;
        (page.messages, page.next_cursor, Some(page.first_message_byte_offset))
    } else if includes.messages {
        (store.get_messages_in_window(&session.id, window, role, usize::MAX, false)?, None, None)
    } else {
        (Vec::new(), None, None)
    };
    let usage_events =
        if includes.usage { store.list_usage_events_for_session(&session.id)? } else { Vec::new() };
    let events = if includes.events {
        store.list_session_events_for_session(&session.id)?
    } else {
        Vec::new()
    };

    match format {
        SessionDetailFormat::Text => {
            for revision in &revisions {
                println!(
                    "Version: {}{}",
                    revision["digest"].as_str().unwrap_or_default(),
                    if revision["current"] == true { " (current)" } else { "" }
                );
            }
            println!("Host: {}", crate::host::label(&session.locations));
            for location in &session.locations {
                if let Some(path) = &location.source_file_path {
                    println!("  {}: {path}", location.host.name);
                }
            }
            print!("{}", transcript::render_plain(&session, &messages));
            if !usage_events.is_empty() {
                println!("Usage events: {}", usage_events.len());
            }
            if !events.is_empty() {
                println!("Session events: {}", events.len());
            }
            if let Some(cursor) = next_cursor {
                eprintln!("Continue with --cursor '{}'.", cursor.replace('\'', "'\\''"));
            }
        }
        SessionDetailFormat::Json | SessionDetailFormat::Jsonl => {
            let value = build_session_show_value(
                &store,
                session,
                messages,
                usage_events,
                events,
                revisions,
                paging,
                next_cursor.as_deref(),
                first_message_byte_offset,
            )?;
            let output = if matches!(format, SessionDetailFormat::Json) {
                serde_json::to_string_pretty(&value)?
            } else {
                serde_json::to_string(&value)?
            };
            println!("{output}");
        }
    }
    Ok(())
}

fn show_team_session(
    selector: &SessionSelector,
    error: anyhow::Error,
    messages_flag: bool,
    include: Option<&str>,
    window: &MessageWindow,
    role: SessionRoleFilter,
    format: SessionDetailFormat,
) -> Result<()> {
    let (Some(id), None, None) =
        (selector.id.as_deref(), selector.source.as_deref(), selector.source_id.as_deref())
    else {
        return Err(error);
    };
    let Some((hit, answer)) = crate::team_federation::get_session(id) else {
        return Err(error);
    };
    answer.emit_notice();
    let includes = parse_session_includes(include, messages_flag, format)?;
    let session = hit.to_session();
    let mut messages = hit.to_messages();
    let role = match role {
        SessionRoleFilter::All => None,
        SessionRoleFilter::User => Some("user"),
        SessionRoleFilter::Assistant => Some("assistant"),
    };
    messages.retain(|message| {
        let in_role = role.is_none_or(|role| message.role.as_str() == role);
        let in_window = match window.around_seq {
            Some(anchor) => {
                let before = window.before.unwrap_or(3);
                let after = window.after.unwrap_or(3);
                message.seq >= anchor.saturating_sub(before)
                    && message.seq <= anchor.saturating_add(after)
            }
            None => {
                window.from_seq.is_none_or(|from| message.seq >= from)
                    && window.to_seq.is_none_or(|to| message.seq <= to)
            }
        };
        in_role && in_window
    });
    match format {
        SessionDetailFormat::Text => {
            println!("Host: {}", crate::host::label(&session.locations));
            print!("{}", transcript::render_plain(&session, &messages));
        }
        SessionDetailFormat::Json | SessionDetailFormat::Jsonl => {
            let messages = if includes.messages { messages } else { Vec::new() };
            let value = build_team_session_show_value(session, messages, &hit)?;
            let output = if matches!(format, SessionDetailFormat::Json) {
                serde_json::to_string_pretty(&value)?
            } else {
                serde_json::to_string(&value)?
            };
            println!("{output}");
        }
    }
    Ok(())
}

fn build_team_session_show_value(
    session: Session,
    messages: Vec<crate::types::Message>,
    hit: &crate::team_federation::TeamHit,
) -> Result<serde_json::Value> {
    let is_import = session.is_import;
    let locations = serde_json::to_value(&session.locations)?;
    let topology = crate::types::SessionTopology { thread_role: None, parents: Vec::new() };
    let mut value =
        crate::export::session_record_value(session, topology, messages, Vec::new(), Vec::new())?;
    value["session"]["is_import"] = serde_json::json!(is_import);
    value["session"]["native_bound"] = serde_json::json!(false);
    value["session"]["locations"] = locations;
    value["session"]["topology"]["children"] = serde_json::json!([]);
    value["related"] = serde_json::json!([]);
    value["team"] = serde_json::json!({
        "author": hit.author,
        "outcome_badge": hit.outcome_badge,
        "web_url": hit.web_url,
    });
    Ok(value)
}

#[expect(clippy::too_many_arguments, reason = "Keep the existing command arguments together")]
fn build_session_show_value(
    store: &Store,
    session: Session,
    messages: Vec<crate::types::Message>,
    usage_events: Vec<crate::types::SessionUsageEventRecord>,
    events: Vec<crate::types::SessionEventRecord>,
    revisions: Vec<serde_json::Value>,
    paging: bool,
    next_cursor: Option<&str>,
    first_message_byte_offset: Option<usize>,
) -> Result<serde_json::Value> {
    let target_id = session.id.clone();
    let is_import = session.is_import;
    let native_bound = !is_import && store.has_native_binding(&target_id)?;
    let topology = store.session_topology(&target_id)?;
    let children: Vec<TopologyChildSummary> = store
        .child_subagent_links(&target_id)?
        .into_iter()
        .map(|(relation, child)| TopologyChildSummary {
            id: child.id,
            source: child.source,
            source_id: child.source_id,
            relation: relation.as_str(),
            title: child.title,
            message_count: child.message_count,
            started_at: child.started_at,
        })
        .collect();
    let related_graph = RelatedSessionGraph::for_session(store, &session)?;
    let related: Vec<RelatedSessionJson> = related_graph
        .related
        .into_iter()
        .filter(|item| item.session.id != target_id)
        .map(|item| RelatedSessionJson {
            id: item.session.id,
            source: item.session.source,
            source_id: item.session.source_id,
            parent_id: item.parent_id,
            depth: item.depth,
            relation: item.relation.as_str(),
            via: item.via,
            role_label: item.role_label,
            title: item.display_title,
            message_count: item.session.message_count,
            started_at: item.session.started_at,
        })
        .collect();
    let locations = serde_json::to_value(&session.locations)?;
    let mut value =
        crate::export::session_record_value(session, topology, messages, usage_events, events)?;
    value["session"]["is_import"] = serde_json::json!(is_import);
    value["session"]["native_bound"] = serde_json::json!(native_bound);
    value["session"]["locations"] = locations;
    value["session"]["topology"]["children"] = serde_json::to_value(children)?;
    let meta = store.team_meta(&target_id)?;
    if let Some(branch) = meta.git_branch {
        value["session"]["git_branch"] = serde_json::json!(branch);
    }
    if let Some(commit) = meta.head_commit {
        value["session"]["head_commit"] = serde_json::json!(commit);
    }
    if meta.team_retracted {
        value["session"]["local_only"] = serde_json::json!(true);
    }
    let observations = store.git_observations(&target_id)?;
    if !observations.is_empty() {
        value["session"]["git_observations"] = serde_json::to_value(observations)?;
    }
    value["related"] = serde_json::to_value(related)?;
    if !revisions.is_empty() {
        value["revisions"] = serde_json::to_value(revisions)?;
    }
    if paging {
        value["next_cursor"] = serde_json::json!(next_cursor);
        value["truncated"] = serde_json::json!(next_cursor.is_some());
        value["first_message_byte_offset"] = serde_json::json!(first_message_byte_offset);
    }
    Ok(value)
}

fn parse_session_includes(
    include: Option<&str>,
    messages_flag: bool,
    format: SessionDetailFormat,
) -> Result<ExportIncludes> {
    let includes = ExportIncludes {
        messages: matches!(format, SessionDetailFormat::Text) || messages_flag,
        usage: false,
        usage_ownership: false,
        events: false,
    };
    let Some(include) = include else {
        return Ok(includes);
    };
    let includes = crate::export::apply_include_filter(includes, include)?;
    anyhow::ensure!(!includes.usage_ownership, "--include usage-ownership requires export");
    Ok(includes)
}

#[cfg(test)]
mod tests;
