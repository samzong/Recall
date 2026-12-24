use crate::adapters::RawMessage as Msg;
use crate::adapters::events::{EventContext as Ctx, bounded_summary};
use crate::types::{RawSessionEvent as Ev, Role};
use serde_json::{Map, Value};
type OptVals<'a> = &'a [Option<&'a Value>];
type OptStr = Option<String>;
type TsFn = fn(&Value) -> Option<i64>;
const EXIT_PTRS: &str = "/exitCode /exit_code /exit /exitStatus /metadata/exit /metadata/exitCode /metadata/exit_code /structuredContent/exit_code /structuredContent/exitCode /meta/exit_code /meta/exitCode /result/exitCode /result/exit_code /resultDisplay/exitCode";
const ERR_PTRS: &str = "/error /errorMessage /error_message /error/message /metadata/error /result/error /result/error/message";
const T_FLAGS: &str =
    "/truncated /isTruncated /outputTruncated /meta/truncated /metadata/truncated";
const T_BYTES: &str = "/originalBytes /original_bytes /totalBytes /fullBytes /fullLength /meta/originalBytes /metadata/originalBytes";
const TB_PTRS: &str = "/tokens_before /tokensBefore /originalTokenCount";
const TA_PTRS: &str = "/tokens_after /tokensAfter /newTokenCount";

fn pick<T>(v: OptVals<'_>, ptrs: &str, f: impl Fn(&Value) -> Option<T>) -> Option<T> {
    v.iter().flatten().find_map(|x| ptrs.split(' ').find_map(|p| x.pointer(p).and_then(&f)))
}
pub(crate) fn non_empty(v: Option<&Value>) -> OptStr {
    v.and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(str::to_string)
}
pub(crate) fn json_id(v: Option<&Value>) -> OptStr {
    match v? {
        Value::String(_) => non_empty(v).filter(|t| t != "unknown"),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}
pub(crate) fn first_str(v: OptVals<'_>, p: &[&str]) -> OptStr {
    v.iter().flatten().find_map(|x| p.iter().find_map(|k| non_empty(x.pointer(k))))
}
pub(crate) fn first_ts(v: OptVals<'_>, p: &[&str], f: TsFn) -> Option<i64> {
    v.iter().flatten().find_map(|x| p.iter().find_map(|k| x.pointer(k).and_then(f)))
}

pub(crate) fn extract_exit_code(v: OptVals<'_>, s: Option<&str>) -> Option<i64> {
    let ps = ["Exit code:", "Exit Code:", "exit code:", "exit_code:", "exit status "];
    let one = |l: &str, p| {
        let tok = l.trim().strip_prefix(p)?.split_whitespace().next()?;
        tok.trim_end_matches(['.', ',', ':']).parse().ok()
    };
    pick(v, EXIT_PTRS, Value::as_i64)
        .or_else(|| s?.lines().find_map(|l| ps.iter().find_map(|p| one(l, p))))
}

pub(crate) fn apply_error(ev: &mut Ev, v: OptVals<'_>, fail: bool, fb: Option<&str>) {
    let ne = |x: &Value| non_empty(Some(x));
    let fbs = fail.then_some(fb).flatten().map(str::trim).filter(|s| !s.is_empty());
    let raw = pick(v, ERR_PTRS, ne)
        .or_else(|| fail.then(|| pick(v, "/stderr", ne)).flatten())
        .or_else(|| fbs.map(str::to_string));
    if let Some(raw) = raw {
        let cut = raw.len() > 512;
        ev.error_message =
            Some(if cut { format!("{}…", &raw[..raw.floor_char_boundary(512)]) } else { raw });
    }
}
pub(crate) fn truncation_meta(v: OptVals<'_>) -> (bool, Option<u64>) {
    let flag = pick(v, T_FLAGS, |x| x.as_bool().filter(|&b| b)).is_some();
    let max_one = |x: &&Value| T_BYTES.split(' ').filter_map(|p| x.pointer(p)?.as_u64()).max();
    let bytes = v.iter().flatten().filter_map(max_one).max();
    (flag || bytes.is_some(), bytes)
}
pub(crate) fn apply_truncation(ev: &mut Ev, v: OptVals<'_>, len: Option<usize>) {
    let (native, nb) = truncation_meta(v);
    let sb = len.filter(|&n| n > 4096).map(|n| n as u64);
    if native || sb.is_some() {
        ev.truncated = true;
        ev.original_bytes = [ev.original_bytes, nb, sb].into_iter().flatten().max();
    }
}
pub(crate) fn apply_msg_meta(m: &mut Msg, v: OptVals<'_>, id: OptStr, mdl: OptStr, cmp: bool) {
    if matches!(m.role, Role::Assistant) {
        (m.response_id, m.model) = (id, mdl);
    }
    (m.truncated, m.original_bytes) = truncation_meta(v);
    m.is_compaction = cmp;
}
pub(crate) fn build_compaction(v: &Value, ctx: Ctx, fb: OptStr, f: TsFn) -> Ev {
    let p = "compaction compression summarization".split(' ').find_map(|k| v.get(k)).unwrap_or(v);
    let both = [Some(p), Some(v)];
    let raw = first_str(&both, &["/summary", "/text"]).or(fb);
    let r = match p.get("reason").and_then(Value::as_str).map(str::trim) {
        Some("auto") => Some("limit"),
        Some("manual") => Some("user"),
        Some(s) if !s.is_empty() => Some(s),
        _ => p.get("auto").and_then(Value::as_bool).map(|a| if a { "limit" } else { "user" }),
    };
    let trig = first_str(&both, &["/trigger"]).or_else(|| r.map(str::to_string));
    let items = [
        ("trigger", trig.map(Value::from)),
        ("boundary", first_str(&both, &["/boundary"]).map(Value::from)),
        ("tokens_before", pick(&[Some(p)], TB_PTRS, Value::as_u64).map(Value::from)),
        ("tokens_after", pick(&[Some(p)], TA_PTRS, Value::as_u64).map(Value::from)),
    ];
    let a: Map<String, Value> =
        items.into_iter().filter_map(|(k, v)| Some((k.into(), v?))).collect();
    let mut ev = ctx.event("compaction", "system");
    ev.started_at = pick(&both, "/time/start /startedAt /startTime", f).or(ev.timestamp);
    ev.ended_at = pick(&both, "/time/end /endedAt /endTime", f);
    ev.attrs_json = (!a.is_empty()).then(|| Value::Object(a).to_string());
    apply_truncation(&mut ev, &both, raw.as_ref().map(String::len));
    ev.summary = raw.map(bounded_summary);
    ev
}
