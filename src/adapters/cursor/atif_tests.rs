use std::collections::{HashMap, HashSet};
use std::process::Command;

use rusqlite::Connection;
use serde_json::{Value, json};

use super::*;
use crate::db::store::Store;
use crate::export::{ExportFormat, ExportTransform, MessageMode, run_cli_with_format};
use crate::sync::persist_raw_session_for_conformance as persist;

pub(super) fn export_and_validate(store: &Store) -> Vec<Value> {
    let (mut buf, f, m) = (Vec::new(), ExportFormat::AtifV2, MessageMode::All);
    let (src, a, b, d, g) = (Some("cursor"), None, None, None, ExportTransform::default());
    run_cli_with_format(store, &mut buf, f, src, a, Some("all"), b, 0, d, m, false, false, g)
        .unwrap();
    let ndjson = String::from_utf8(buf).unwrap();
    let tmp = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(tmp.path(), &ndjson).unwrap();
    let py = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/contract_atif_v2.py");
    let bins = if cfg!(windows) { ["python", "python3"] } else { ["python3", "python"] };
    let run = |b| Command::new(b).args([py.as_os_str(), tmp.path().as_os_str()]).output();
    let out = bins.into_iter().find_map(|b| run(b).ok()).unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    ndjson.lines().map(|l| serde_json::from_str(l).unwrap()).collect()
}

#[test]
fn cursor_composer_v44_atif_v2_conformance() {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(
        "CREATE TABLE cursorDiskKV (key TEXT PRIMARY KEY, value TEXT);
         CREATE TABLE ItemTable (key TEXT PRIMARY KEY, value TEXT);",
    )
    .unwrap();
    let put = |k: &str, v: Value| {
        conn.execute("INSERT INTO cursorDiskKV VALUES (?1, ?2)", [k, &v.to_string()]).unwrap();
    };
    put(
        "composerData:cur-p",
        json!({"composerId":"cur-p","name":"Parent","createdAt":1760400000000_i64,"lastUpdatedAt":1760400010000_i64,"fullConversationHeadersOnly":[{"bubbleId":"pb1","type":2}]}),
    );
    put(
        "bubbleId:cur-p:pb1",
        json!({"bubbleId":"pb1","type":2,"text":"delegating","createdAt":1760400001000_i64,"modelInfo":{"modelName":"claude-sonnet-4"},"toolFormerData":{"toolCallId":"cur-spawn-1","name":"Task","status":"completed","params":{"prompt":"test"},"result":"{\"composerId\":\"cur-c\"}"}}),
    );
    put(
        "composerData:cur-c",
        json!({"composerId":"cur-c","name":"Child","createdAt":1760400002000_i64,"lastUpdatedAt":1760400020000_i64,"subagentInfo":{"parentComposerId":"cur-p","parentToolCallId":"cur-spawn-1"},"fullConversationHeadersOnly":[{"bubbleId":"cb1","type":2},{"bubbleId":"cb2","type":2},{"bubbleId":"cb3","type":2}]}),
    );
    put(
        "bubbleId:cur-c:cb1",
        json!({"bubbleId":"cb1","type":2,"text":"running","createdAt":1760400003000_i64,"responseId":"resp-cb1","modelInfo":{"modelName":"claude-sonnet-4"},"toolFormerData":{"toolCallId":"cur-sh-1","name":"run_terminal_command_v2","status":"error","startedAt":1760400004000_i64,"endedAt":1760400006000_i64,"params":{"command":"cargo test"},"result":json!({"exitCode":127,"error":"cmd missing","output":"C".repeat(5000)}).to_string()}}),
    );
    put(
        "bubbleId:cur-c:cb2",
        json!({"bubbleId":"cb2","type":2,"text":"checking","createdAt":1760400007000_i64,"requestId":"req-cb2","modelType":"claude-sonnet-4","toolFormerData":{"toolCallId":"cur-rd-1","name":"run_terminal_command","status":"error","startedAt":1760400007000_i64,"endedAt":1760400008000_i64,"params":{"command":"cat missing"},"result":json!({"exitCode":1,"error":"E".repeat(600),"output":"short"}).to_string()}}),
    );
    put(
        "bubbleId:cur-c:cb3",
        json!({"bubbleId":"cb3","type":2,"text":"Context compacted","createdAt":1760400009000_i64,"isCompaction":true,"compaction":{"trigger":"limit","summary":"Cursor compacted","tokensBefore":60000,"tokensAfter":5000}}),
    );
    let ctx = AdapterSyncContext::empty_for_test("cursor");
    let (tp, mut tm, si) = (HashMap::new(), HashMap::new(), HashSet::new());
    let scanned = scan_for_sync_conn(&conn, &ctx, None, true, &tp, &mut tm, &si).unwrap();
    let mut store = Store::open_in_memory().unwrap();
    for raw in scanned.sessions {
        store = persist(store, "cursor", raw).unwrap();
    }
    let recs = export_and_validate(&store);
    let ext = "/trajectory/extensions/io.github.recall-org.recall/source_id";
    let traj = recs.iter().find(|r| r.pointer(ext) == Some(&Value::from("cur-c"))).unwrap();
    assert_eq!(traj["trajectory"]["parent_reason"], "subagent");
    assert_eq!(traj["trajectory"]["parent_action_id"], "cur-spawn-1");
    assert_eq!(traj["trajectory"]["agent"]["model"]["name"], "claude-sonnet-4");
    let tid = &traj["trajectory_id"];
    let steps: Vec<_> =
        recs.iter().filter(|r| r["type"] == "step" && &r["trajectory_id"] == tid).collect();
    let s1 = steps.iter().find(|s| s["step"]["metrics"]["response_id"] == "resp-cb1").unwrap();
    let a1 = &s1["step"]["actions"][0];
    assert_eq!(s1["step"]["model"]["name"], "claude-sonnet-4");
    assert_eq!(a1["canonical"]["shell_command"]["exit_code"], 127);
    assert!(a1["start_time"].is_string() && a1["end_time"].is_string());
    assert_eq!(a1["errored"], true);
    assert_eq!(a1["error"]["message"], "cmd missing");
    let ob = a1.pointer("/modified_fields/output/truncation/original_bytes");
    assert!(ob.and_then(Value::as_u64).unwrap() > 4096);
    let s2 = steps.iter().find(|s| s["step"]["metrics"]["response_id"] == "req-cb2").unwrap();
    let a2 = &s2["step"]["actions"][0];
    assert_eq!(a2["canonical"]["shell_command"]["exit_code"], 1);
    assert!(a2["error"]["message"].as_str().unwrap().ends_with('…'));
    assert!(a2.pointer("/modified_fields/output/truncation").is_none());
    assert!(steps.iter().any(|s| s["step"]["compaction"]["trigger"] == "limit"
        && s["step"]["compaction"]["summary"].is_string()));
}
