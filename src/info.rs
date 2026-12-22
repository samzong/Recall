use std::collections::HashMap;

use anyhow::Result;

use crate::adapters;
use crate::config::AppConfig;
use crate::db::session_store::IndexedSourceStats;
use crate::db::store::Store;

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub(crate) enum InfoFormat {
    Text,
    Json,
}

#[derive(serde::Serialize)]
struct SourceSummary {
    label: String,
    id: String,
    sessions: u64,
    messages: u64,
    range: String,
    error: Option<String>,
}

pub(crate) fn build_commit() -> Option<&'static str> {
    normalize_commit(option_env!("RECALL_GIT_COMMIT"))
}

fn normalize_commit(raw: Option<&str>) -> Option<&str> {
    let trimmed = raw?.trim();
    if trimmed.len() < 7
        || trimmed.len() > 40
        || !trimmed.bytes().all(|byte| byte.is_ascii_hexdigit())
    {
        return None;
    }
    Some(&trimmed[..7])
}

fn format_version_banner(version: &str, commit: Option<&str>) -> String {
    match commit {
        Some(commit) => format!("Recall {version} ({commit})"),
        None => format!("Recall {version}"),
    }
}

pub(crate) fn run(format: InfoFormat) -> Result<()> {
    let labels = adapters::source_labels();
    let mut config = AppConfig::load()?;
    config.normalize_sources(&labels);
    let store = Store::open_for_read()?;
    let source_stats = store.indexed_source_stats()?;
    let remote = crate::remote::load_settings()?;

    let rows = source_summaries(&labels, &source_stats);
    let grand_sessions = rows.iter().map(|row| row.sessions).sum::<u64>();
    let grand_messages = rows.iter().map(|row| row.messages).sum::<u64>();

    if matches!(format, InfoFormat::Json) {
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "version": env!("CARGO_PKG_VERSION"),
                "commit": build_commit(),
                "protocol_version": crate::PROTOCOL_VERSION,
                "scope": crate::project_scope::try_info_scope().ok().map(|scope| scope.envelope()),
                "schemas": {
                    "export_record": crate::export::RECORD_SCHEMA_VERSION,
                    "database": crate::db::schema::current_schema_version()
                },
                "sources": rows,
                "remote": remote,
                "settings": {
                    "enabled_sources": labels
                        .iter()
                        .filter(|(id, _)| config.is_source_enabled(id))
                        .map(|(id, label)| serde_json::json!({
                            "id": id,
                            "label": label
                        }))
                        .collect::<Vec<_>>(),
                    "time_scope": config.sync_window.label()
                }
            }))?
        );
        return Ok(());
    }

    println!("{}", format_version_banner(env!("CARGO_PKG_VERSION"), build_commit()));
    println!();

    if let Some(remote) = &remote {
        let provider = remote
            .connection
            .as_ref()
            .map_or("disconnected", |connection| connection.provider.as_str());
        println!("Remote: {provider} | host: {}", remote.host.name);
        if let Some(connection) = &remote.connection {
            println!("Upload scope: {}", connection.scope.value().unwrap_or("all"));
        }
    }

    let source_width = rows
        .iter()
        .map(|row| format!("{} ({})", row.label, row.id).len())
        .max()
        .unwrap_or(12)
        .max("Source".len());
    let sessions_width = rows
        .iter()
        .map(|row| row.sessions.to_string().len())
        .max()
        .unwrap_or(1)
        .max("Sessions".len())
        .max(grand_sessions.to_string().len());
    let messages_width = rows
        .iter()
        .map(|row| row.messages.to_string().len())
        .max()
        .unwrap_or(1)
        .max("Messages".len())
        .max(grand_messages.to_string().len());

    println!("Indexed Sources");
    println!(
        "  {source:<source_width$}  {sessions:>sessions_width$}  {messages:>messages_width$}  Range",
        source = "Source",
        sessions = "Sessions",
        messages = "Messages"
    );
    for row in rows {
        let source = format!("{} ({})", row.label, row.id);
        println!(
            "  {source:<source_width$}  {sessions:>sessions_width$}  {messages:>messages_width$}  {range}",
            sessions = row.sessions,
            messages = row.messages,
            range = row.range
        );
    }
    println!(
        "  {source:<source_width$}  {sessions:>sessions_width$}  {messages:>messages_width$}",
        source = "Total indexed",
        sessions = grand_sessions,
        messages = grand_messages
    );

    println!();
    println!("Settings");
    println!(
        "  Sources     {}",
        labels
            .iter()
            .filter(|(id, _)| config.is_source_enabled(id))
            .map(|(_, label)| label.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    );
    println!("  Time scope  {}", config.sync_window.label());

    println!();
    println!("Tip: open the TUI and press Ctrl+S to sync, Ctrl+P to edit settings.");

    Ok(())
}

fn source_summaries(
    labels: &[(String, String)],
    source_stats: &HashMap<String, IndexedSourceStats>,
) -> Vec<SourceSummary> {
    let mut sources = labels.to_vec();
    let mut unknown_sources = source_stats
        .keys()
        .filter(|source| !labels.iter().any(|(id, _)| id == *source))
        .cloned()
        .collect::<Vec<_>>();
    unknown_sources.sort();
    sources.extend(unknown_sources.into_iter().map(|id| (id.clone(), id)));

    sources
        .into_iter()
        .map(|(id, label)| {
            let stats = source_stats.get(&id);
            SourceSummary {
                label,
                sessions: stats.map_or(0, |stats| stats.sessions),
                messages: stats.map_or(0, |stats| stats.messages),
                range: format_date_range(
                    stats.and_then(|stats| stats.oldest_started_at),
                    stats.and_then(|stats| stats.newest_started_at),
                ),
                id,
                error: None,
            }
        })
        .collect()
}

fn format_date_range(oldest: Option<i64>, newest: Option<i64>) -> String {
    if oldest.is_none() && newest.is_none() {
        return "-".to_string();
    }

    let oldest = oldest
        .and_then(|ms| jiff::Timestamp::from_millisecond(ms).ok())
        .map_or_else(|| "-".to_string(), |dt| dt.strftime("%Y-%m-%d").to_string());
    let newest = newest
        .and_then(|ms| jiff::Timestamp::from_millisecond(ms).ok())
        .map_or_else(|| "-".to_string(), |dt| dt.strftime("%Y-%m-%d").to_string());

    format!("{oldest} -> {newest}")
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;
    use crate::db::session_store::IndexedSourceStats;

    #[test]
    fn source_summaries_include_unregistered_indexed_sources() {
        let labels = vec![("codex".to_string(), "CDX".to_string())];
        let stats = HashMap::from([
            (
                "codex".to_string(),
                IndexedSourceStats {
                    sessions: 1,
                    messages: 2,
                    oldest_started_at: Some(10),
                    newest_started_at: Some(20),
                },
            ),
            (
                "future-agent".to_string(),
                IndexedSourceStats {
                    sessions: 3,
                    messages: 4,
                    oldest_started_at: Some(30),
                    newest_started_at: Some(40),
                },
            ),
        ]);

        let rows = source_summaries(&labels, &stats);

        assert_eq!(
            rows.iter().map(|row| row.id.as_str()).collect::<Vec<_>>(),
            ["codex", "future-agent"]
        );
        assert_eq!(rows[1].label, "future-agent");
        assert_eq!(rows[1].sessions, 3);
        assert_eq!(rows[1].messages, 4);
    }

    #[test]
    fn normalize_commit_accepts_hex_and_rejects_invalid_values() {
        assert_eq!(
            normalize_commit(Some("b95b3413ae7efd2e22972fbfe2aa0c138e8c3cce")),
            Some("b95b341")
        );
        assert_eq!(normalize_commit(Some("  b95b341\n")), Some("b95b341"));
        assert_eq!(normalize_commit(Some("b95b34")), None);
        assert_eq!(normalize_commit(Some("not-hex")), None);
        assert_eq!(normalize_commit(Some("")), None);
        assert_eq!(normalize_commit(None), None);
    }

    #[test]
    fn format_version_banner_handles_present_and_absent_commit() {
        assert_eq!(
            format_version_banner("1.3.0-rc.1", Some("b95b341")),
            "Recall 1.3.0-rc.1 (b95b341)"
        );
        assert_eq!(format_version_banner("1.3.0-rc.1", None), "Recall 1.3.0-rc.1");
    }
}
