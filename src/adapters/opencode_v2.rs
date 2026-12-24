use std::collections::{HashMap, HashSet};

use rusqlite::{Connection, params_from_iter};
use serde_json::Value;
use tracing::warn;

use super::{
    EVENT_PARSER_VERSION, RawMessage, RawSessionEvent, RawUsageEvent, Role, ScanOptions,
    atif_meta as am, find_spawn_call_id, opencode_json_ts,
};
use crate::adapters::events::EventContext;

#[derive(Default)]
pub(super) struct SessionData {
    pub messages: HashMap<String, Vec<RawMessage>>,
    pub usage: HashMap<String, Vec<RawUsageEvent>>,
    pub events: HashMap<String, Vec<RawSessionEvent>>,
}

pub(super) fn lookup_parent_action(conn: &Connection, parent: &str, child: &str) -> Option<String> {
    let sql = "SELECT data FROM session_message
        WHERE session_id = ?1 AND type = 'assistant' AND json_valid(data) ORDER BY seq, id";
    let mut stmt = conn.prepare(sql).ok()?;
    let rows = stmt.query_map([parent], |r| r.get::<_, String>(0)).ok()?;
    for raw in rows.flatten() {
        let Ok(msg) = serde_json::from_str::<Value>(&raw) else {
            continue;
        };
        let Some(items) = msg.get("content").and_then(Value::as_array) else {
            continue;
        };
        for item in items.iter().filter(|i| i.get("type").and_then(Value::as_str) == Some("tool")) {
            if let Some(call_id) = find_spawn_call_id(item, child) {
                return Some(call_id);
            }
        }
    }
    None
}

pub(super) fn load_chunk(
    conn: &Connection,
    session_ids: &[String],
    include_events: bool,
    sessions: &HashMap<&str, &super::SessionRow>,
    base_counts: &HashMap<String, u32>,
) -> anyhow::Result<SessionData> {
    let placeholders = std::iter::repeat_n("?", session_ids.len()).collect::<Vec<_>>().join(", ");
    let mut stmt = conn.prepare(&format!(
        "SELECT session_id, id, type, data, time_created FROM session_message
         WHERE session_id IN ({placeholders}) ORDER BY session_id, seq, id"
    ))?;
    let rows = stmt.query_map(params_from_iter(session_ids.iter()), |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, String>(3)?,
            super::sqlite_millis(row, 4)?,
        ))
    })?;
    let rows = rows.collect::<rusqlite::Result<Vec<_>>>()?;
    let mut cwd = HashMap::new();
    let mut first_switch = HashSet::new();
    for (sid, _, kind, encoded, _) in &rows {
        if kind == "location-switched" && first_switch.insert(sid.clone()) {
            let previous = serde_json::from_str::<Value>(encoded).ok().and_then(|value| {
                value
                    .pointer("/previous/location/directory")
                    .and_then(Value::as_str)
                    .map(str::to_string)
            });
            cwd.insert(sid.clone(), previous);
        }
    }
    let mut result = SessionData::default();
    for row in rows {
        let (sid, id, kind, encoded, timestamp) = row;
        // A location switch only updates the cwd map, so it must run even when
        // it sits inside the copied prefix: post-upgrade tool events keep the
        // directory the copy recorded.
        if kind == "location-switched" {
            if let Ok(data) = serde_json::from_str::<Value>(&encoded) {
                cwd.insert(
                    sid,
                    data.pointer("/location/directory").and_then(Value::as_str).map(str::to_string),
                );
            }
            continue;
        }
        // In a mixed-schema session the V2 copy duplicates legacy history and
        // can lose tokens and patch events; only accept rows that continue it.
        let session = sessions.get(sid.as_str());
        if let Some(tail) = session.and_then(|s| s.legacy_tail)
            && timestamp.is_none_or(|ts| ts <= tail)
        {
            continue;
        }
        let data: Value = match serde_json::from_str(&encoded) {
            Ok(value) => value,
            Err(error) => {
                warn!(message_id = %id, %error, "skipping malformed OpenCode v2 message");
                continue;
            }
        };
        let base = base_counts.get(&sid).copied().unwrap_or(0);
        let messages = result.messages.entry(sid.clone()).or_default();
        let resp_id = am::first_str(&[Some(&data)], &["/responseId", "/responseID", "/id"])
            .or_else(|| (!id.trim().is_empty()).then(|| id.trim().to_string()));
        let model = am::first_str(&[Some(&data)], &["/model/id", "/modelID", "/model"]);
        let flag = |k| data.get(k).and_then(Value::as_bool).unwrap_or(false);
        let cmp = flag("isCompaction") || flag("summary");
        let mut last_seq = None;
        for text in visible_text(&kind, &data) {
            let mut raw = RawMessage {
                role: if kind == "user" { Role::User } else { Role::Assistant },
                content: text.to_string(),
                timestamp,
                ..Default::default()
            };
            am::apply_msg_meta(&mut raw, &[Some(&data)], resp_id.clone(), model.clone(), cmp);
            last_seq = Some(base.saturating_add(u32::try_from(messages.len())?));
            messages.push(raw);
        }
        if kind != "assistant" && kind != "compaction" {
            continue;
        }
        if data.get("tokens").is_some_and(Value::is_object) {
            let normalized = serde_json::json!({
                "tokens": data["tokens"],
                "modelID": data.pointer("/model/id"),
                "providerID": data.pointer("/model/providerID"),
            });
            let usage = result.usage.entry(sid.clone()).or_default();
            if let Some(mut event) = super::parse_usage_event(
                &id,
                &normalized.to_string(),
                timestamp.unwrap_or(0),
                u32::try_from(usage.len())?,
            ) {
                event.message_seq = last_seq;
                usage.push(event);
            }
        }
        if include_events
            && kind == "compaction"
            && data.get("status").and_then(Value::as_str) != Some("failed")
        {
            let events = result.events.entry(sid).or_default();
            let ctx = EventContext {
                event_seq: u32::try_from(events.len())?,
                timestamp,
                source_path: conn.path().filter(|path| !path.is_empty()).map(str::to_string),
                source_event_id: Some(format!("v2:{id}:compaction")),
                message_seq: None,
                parser_version: EVENT_PARSER_VERSION,
            };
            events.push(am::build_compaction(&data, ctx, None, opencode_json_ts));
            continue;
        }
        if include_events && kind == "assistant" {
            let directory = match cwd.get(&sid) {
                Some(location) => location.as_deref(),
                None => session.map(|s| s.directory.as_str()),
            };
            let events = result.events.entry(sid).or_default();
            for (index, tool) in data
                .get("content")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .enumerate()
                .filter(|(_, item)| item.get("type").and_then(Value::as_str) == Some("tool"))
            {
                let Some(mut state) = tool.get("state").and_then(Value::as_object).cloned() else {
                    warn!(message_id = %id, "skipping OpenCode v2 tool without state");
                    continue;
                };
                if let Some(content) = state.get("content").and_then(Value::as_array) {
                    let output = content
                        .iter()
                        .filter(|item| item.get("type").and_then(Value::as_str) == Some("text"))
                        .filter_map(|item| item.get("text").and_then(Value::as_str))
                        .collect::<Vec<_>>()
                        .join("\n");
                    state.insert("output".to_string(), Value::String(output));
                }
                let part = serde_json::json!({
                    "type":"tool", "tool":tool.get("name"), "callID":tool.get("id"),
                    "state":state, "time":tool.get("time"),
                });
                let part_id = format!("v2:{id}:{index}");
                events.extend(super::parse_part_events(
                    (&part_id, &part),
                    (timestamp, last_seq),
                    u32::try_from(events.len())?,
                    conn.path().filter(|path| !path.is_empty()),
                    &id,
                    directory,
                    ScanOptions::OPENCODE_NATIVE,
                ));
            }
        }
    }
    Ok(result)
}

fn visible_text<'a>(kind: &str, data: &'a Value) -> Vec<&'a str> {
    let texts = match kind {
        "user" => data.get("text").and_then(Value::as_str).into_iter().collect(),
        "assistant" => data
            .get("content")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter(|item| item.get("type").and_then(Value::as_str) == Some("text"))
            .filter_map(|item| item.get("text").and_then(Value::as_str))
            .collect(),
        _ => Vec::new(),
    };
    texts.into_iter().filter(|text: &&str| !text.trim().is_empty()).collect()
}

pub(super) fn message_counts(
    conn: &Connection,
    session_ids: &[String],
    legacy_tails: &HashMap<String, i64>,
) -> anyhow::Result<HashMap<String, u32>> {
    // Use the same text projection as the loader, including malformed-message handling.
    let placeholders = std::iter::repeat_n("?", session_ids.len()).collect::<Vec<_>>().join(", ");
    let mut stmt = conn.prepare(&format!(
        "SELECT session_id, type, data, time_created FROM session_message
         WHERE session_id IN ({placeholders}) AND type IN ('user', 'assistant')"
    ))?;
    let rows = stmt.query_map(params_from_iter(session_ids.iter()), |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            super::sqlite_millis(row, 3)?,
        ))
    })?;
    let mut counts = HashMap::new();
    for row in rows {
        let (sid, kind, encoded, timestamp) = row?;
        if let Some(tail) = legacy_tails.get(&sid)
            && timestamp.is_none_or(|ts| ts <= *tail)
        {
            continue;
        }
        if let Ok(data) = serde_json::from_str::<Value>(&encoded) {
            let count = counts.entry(sid).or_insert(0u32);
            *count = count
                .checked_add(u32::try_from(visible_text(&kind, &data).len())?)
                .ok_or_else(|| anyhow::anyhow!("OpenCode message count exceeds u32"))?;
        }
    }
    Ok(counts)
}

#[cfg(test)]
mod tests {
    use super::super::{ScanOptions, scan_with_options};
    use crate::db::store::Store;
    use crate::export::{ExportFormat, ExportTransform, MessageMode, run_cli_with_format};
    use crate::sync::persist_raw_session_for_conformance as persist;
    use rusqlite::Connection;
    use serde_json::Value;
    use std::path::Path;

    #[test]
    fn opencode_v2_v44_atif_v2_conformance() {
        let conn = Connection::open_in_memory().unwrap();
        let (big, err600) = ("O".repeat(5000), "E".repeat(600));
        conn.execute_batch(&format!(
            "CREATE TABLE session_v2 (id TEXT PRIMARY KEY, directory TEXT, title TEXT, parent_id TEXT, time_created INTEGER, time_updated INTEGER);
             CREATE TABLE session_message (id TEXT PRIMARY KEY, session_id TEXT, type TEXT, seq INTEGER, data TEXT, time_created INTEGER, time_updated INTEGER);
             INSERT INTO session_v2 VALUES ('oc2-p','/repo','P',NULL,1760400000000,1760400010000),('oc2-c','/repo','C','oc2-p',1760400002000,1760400020000);
             INSERT INTO session_message VALUES
               ('mp1','oc2-p','assistant',1,'{{\"id\":\"mp1\",\"model\":{{\"id\":\"claude-sonnet-4\",\"providerID\":\"anthropic\"}},\"content\":[{{\"type\":\"text\",\"text\":\"spawning\"}},{{\"type\":\"tool\",\"id\":\"oc2-spawn-1\",\"name\":\"subagent\",\"state\":{{\"status\":\"completed\",\"input\":{{\"prompt\":\"check\"}},\"content\":[{{\"type\":\"text\",\"text\":\"ok\"}}],\"metadata\":{{\"sessionID\":\"oc2-c\"}}}},\"time\":{{\"created\":1760400001000,\"completed\":1760400001500}}}}]}}',1760400001000,1760400001500),
               ('msg_c1','oc2-c','assistant',1,'{{\"id\":\"msg_c1\",\"model\":{{\"id\":\"claude-sonnet-4\",\"providerID\":\"anthropic\"}},\"tokens\":{{\"input\":111,\"output\":22,\"reasoning\":0,\"cache\":{{\"read\":0,\"write\":0}}}},\"content\":[{{\"type\":\"text\",\"text\":\"testing v2\"}},{{\"type\":\"tool\",\"id\":\"oc2-sh-1\",\"name\":\"shell\",\"state\":{{\"status\":\"error\",\"input\":{{\"command\":\"cargo test\"}},\"error\":{{\"type\":\"tool.execution\",\"message\":\"test failed\"}},\"content\":[{{\"type\":\"text\",\"text\":\"{big}\"}}],\"metadata\":{{\"exit\":2}}}},\"time\":{{\"created\":1760400003500,\"ran\":1760400004000,\"completed\":1760400006000}}}},{{\"type\":\"tool\",\"id\":\"oc2-rd-1\",\"name\":\"read\",\"state\":{{\"status\":\"error\",\"input\":{{\"filePath\":\"src/a.rs\"}},\"error\":{{\"type\":\"tool.execution\",\"message\":\"{err600}\"}}}},\"time\":{{\"created\":1760400007000,\"completed\":1760400008000}}}}]}}',1760400003000,1760400008000),
               ('cmp1','oc2-c','compaction',2,'{{\"id\":\"cmp1\",\"status\":\"completed\",\"reason\":\"auto\",\"summary\":\"Compacted v2 history\",\"model\":{{\"id\":\"compressor\",\"providerID\":\"anthropic\"}},\"tokens\":{{\"input\":12,\"output\":3,\"reasoning\":0,\"cache\":{{\"read\":0,\"write\":0}}}}}}',1760400009000,1760400009500),
               ('cmp_fail','oc2-c','compaction',3,'{{\"id\":\"cmp_fail\",\"status\":\"failed\",\"reason\":\"manual\",\"error\":{{\"type\":\"api\",\"message\":\"boom\"}}}}',1760400010000,1760400010000);"
        ))
        .unwrap();
        let mut s = Store::open_in_memory().unwrap();
        for raw in scan_with_options(&conn, true, ScanOptions::OPENCODE_NATIVE).unwrap() {
            if raw.source_id == "oc2-c" {
                assert_eq!(raw.events[0].message_seq, Some(0));
                assert_eq!(raw.usage_events[0].message_seq, Some(0));
            }
            s = persist(s, "opencode", raw).unwrap();
        }
        let (mut buf, f, m) = (Vec::new(), ExportFormat::AtifV2, MessageMode::All);
        let (src, a, b, d, g) = (Some("opencode"), None, None, None, ExportTransform::default());
        run_cli_with_format(&s, &mut buf, f, src, a, Some("all"), b, 0, d, m, false, false, g)
            .unwrap();
        let (dir, ndjson) = (tempfile::tempdir().unwrap(), String::from_utf8(buf).unwrap());
        let out_f = dir.path().join("out.jsonl");
        std::fs::write(&out_f, &ndjson).unwrap();
        let py = Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/contract_atif_v2.py");
        let bins = if cfg!(windows) { ["python", "python3"] } else { ["python3", "python"] };
        let run =
            |b| std::process::Command::new(b).args([py.as_os_str(), out_f.as_os_str()]).output();
        assert!(bins.into_iter().find_map(|b| run(b).ok()).unwrap().status.success());
        let recs: Vec<Value> = ndjson.lines().map(|l| serde_json::from_str(l).unwrap()).collect();
        let ext = "/trajectory/extensions/io.github.recall-org.recall/source_id";
        let t = recs.iter().find(|r| r.pointer(ext) == Some(&Value::from("oc2-c"))).unwrap();
        let steps: Vec<_> =
            recs.iter().filter(|r| r["trajectory_id"] == t["trajectory_id"]).collect();
        let ag = steps.iter().find(|s| s["step"]["metrics"]["response_id"] == "msg_c1").unwrap();
        let (sh, rd) = (&ag["step"]["actions"][0], &ag["step"]["actions"][1]);
        assert_eq!(t["trajectory"]["parent_reason"], "subagent");
        assert_eq!(t["trajectory"]["parent_action_id"], "oc2-spawn-1");
        assert_eq!(ag["step"]["model"]["name"], "claude-sonnet-4");
        assert_eq!(ag["step"]["metrics"]["input_tokens"], 111);
        assert_eq!(sh["canonical"]["shell_command"]["exit_code"], 2);
        assert_eq!(sh["error"]["message"], "test failed");
        assert_eq!(sh["start_time"], "2025-10-14T00:00:04Z");
        assert_eq!(sh["end_time"], "2025-10-14T00:00:06Z");
        assert_eq!(
            sh.pointer("/modified_fields/output/truncation/original_bytes"),
            Some(&Value::from(5000))
        );
        assert!(rd["error"]["message"].as_str().unwrap().ends_with('…'));
        assert!(rd.pointer("/modified_fields/output/truncation").is_none());
        let cmps: Vec<_> = steps.iter().filter(|s| s["step"].get("compaction").is_some()).collect();
        assert_eq!(cmps.len(), 1);
        assert_eq!(cmps[0]["step"]["compaction"]["trigger"], "limit");
        assert_eq!(cmps[0]["step"]["compaction"]["summary"], "Compacted v2 history");
    }
}
