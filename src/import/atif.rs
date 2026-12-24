use std::collections::{HashMap, HashSet};
use std::io::BufRead;

use anyhow::{Result, anyhow, bail};
use serde_json::Value;

use crate::atif::{
    ATIF_DOC_EVENTS, ATIF_DOC_TRAJECTORIES, ATIF_SCHEMA_VERSION, AtifRecord, DocumentType,
    FinalMetrics, InclusiveTokens, MetaRecord, SessionRecord, StepMetrics, StepRecord,
    TrajectoryRecord, parse_rfc3339_ms,
};
use crate::db::store::Store;

use super::{ImportSummary, persist_record};

mod actions;
mod map;
mod steps;
#[cfg(test)]
mod tests;

pub(super) struct ParsedTrajectory {
    pub(super) line_no: usize,
    pub(super) record: TrajectoryRecord,
    pub(super) steps: Vec<StepRecord>,
    next_expected_step: Option<u64>,
}

pub(super) fn is_atif_meta_line(line: &str) -> bool {
    let Ok(Value::Object(obj)) = serde_json::from_str::<Value>(line) else {
        return false;
    };
    if obj.get("type").and_then(Value::as_str) == Some("meta") {
        return true;
    }
    if obj
        .get("meta")
        .and_then(Value::as_object)
        .and_then(|meta| meta.get("schema_version"))
        .is_some()
    {
        return true;
    }
    obj.get("schema_version")
        .and_then(Value::as_str)
        .is_some_and(|version| version.starts_with("ATIF-"))
}

pub(super) fn import_atif_jsonl<R: BufRead>(
    store: &Store,
    dry_run: bool,
    first_line_no: usize,
    first_line: &str,
    reader: R,
) -> Result<ImportSummary> {
    let meta = parse_atif_meta_header(first_line_no, first_line)?;
    let parsed = parse_atif_stream(first_line_no, reader)?;
    validate_document(&parsed)?;

    let session_traj_counts = count_session_trajectories(&parsed.trajectories);
    let resolved_identities =
        map::resolve_all_identities(&parsed.sessions, &parsed.trajectories, &session_traj_counts)?;

    let mut summary = ImportSummary::default();
    let mut seen: HashSet<(String, String)> = HashSet::new();
    let mut to_persist = Vec::new();

    for (idx, traj) in parsed.trajectories.iter().enumerate() {
        summary.total += 1;
        let identity = &resolved_identities[idx];
        let key = (identity.source.clone(), identity.source_id.clone());
        let parent_session =
            traj.record.session_id.as_deref().and_then(|sid| parsed.sessions.get(sid));
        let traj_count = traj
            .record
            .session_id
            .as_deref()
            .and_then(|sid| session_traj_counts.get(sid).copied())
            .unwrap_or(1);

        if seen.contains(&key)
            || store.is_session_ignored_for_import(
                &identity.source,
                &identity.source_id,
                identity.original_session_id.as_deref(),
            )?
            || store.session_meta(&identity.source, &identity.source_id)?.is_some()
        {
            summary.skipped += 1;
            continue;
        }
        seen.insert(key);
        summary.imported += 1;

        let decoded = map::map_trajectory(
            &meta,
            parent_session,
            traj,
            identity,
            traj_count,
            &parsed,
            &resolved_identities,
        )?;
        if !dry_run {
            to_persist.push(decoded);
        }
    }

    if !dry_run {
        for data in &to_persist {
            persist_record(store, data)?;
        }
    }

    Ok(summary)
}

fn parse_atif_meta_header(line_no: usize, line: &str) -> Result<MetaRecord> {
    let raw: Value = serde_json::from_str(line)
        .map_err(|err| anyhow!("line {line_no}: invalid ATIF meta record: {err}"))?;
    let Some(obj) = raw.as_object() else {
        bail!("line {line_no}: ATIF meta record must be a JSON object");
    };
    let Some(meta_obj) = obj.get("meta").and_then(Value::as_object) else {
        if let Some(version) = obj.get("schema_version").and_then(Value::as_str) {
            bail!(
                "line {line_no}: unsupported ATIF schema_version '{version}'. Recall import supports {ATIF_SCHEMA_VERSION} only."
            );
        }
        bail!("line {line_no}: ATIF meta record must contain a 'meta' object");
    };
    let Some(schema_version) = meta_obj.get("schema_version").and_then(Value::as_str) else {
        bail!("line {line_no}: ATIF meta record must specify string schema_version");
    };
    if schema_version != ATIF_SCHEMA_VERSION {
        bail!(
            "line {line_no}: unsupported ATIF schema_version '{schema_version}'. Recall import supports {ATIF_SCHEMA_VERSION} only."
        );
    }
    let Some(doc_type) = meta_obj.get("document_type").and_then(Value::as_str) else {
        bail!("line {line_no}: ATIF meta record must specify string document_type");
    };
    if doc_type == ATIF_DOC_EVENTS {
        bail!(
            "line {line_no}: ATIF streaming events documents (.atif-e.jsonl) are not supported by recall import. Consolidate the stream into a trajectories (.atif.jsonl) document first."
        );
    }
    if doc_type != ATIF_DOC_TRAJECTORIES {
        bail!(
            "line {line_no}: unsupported ATIF document_type '{doc_type}'. Recall import supports consolidated '{ATIF_DOC_TRAJECTORIES}' documents only."
        );
    }
    let record: AtifRecord = serde_json::from_value(raw)
        .map_err(|err| anyhow!("line {line_no}: invalid ATIF meta record: {err}"))?;
    let AtifRecord::Meta(meta) = record else {
        bail!("line {line_no}: first ATIF record must have type 'meta'");
    };
    if meta.meta.document_type != DocumentType::Trajectories {
        bail!(
            "line {line_no}: ATIF streaming events documents (.atif-e.jsonl) are not supported by recall import. Consolidate the stream into a trajectories (.atif.jsonl) document first."
        );
    }
    if let Some(create_time) = meta.meta.create_time.as_deref() {
        parse_rfc3339_ms(create_time)
            .map_err(|err| anyhow!("line {line_no}: invalid meta.create_time: {err}"))?;
    }
    Ok(meta)
}

pub(super) struct ParsedAtifDocument {
    pub(super) sessions: HashMap<String, SessionRecord>,
    pub(super) trajectories: Vec<ParsedTrajectory>,
    pub(super) trajectory_index: HashMap<String, usize>,
}

fn parse_atif_stream<R: BufRead>(first_line_no: usize, reader: R) -> Result<ParsedAtifDocument> {
    let mut sessions: HashMap<String, SessionRecord> = HashMap::new();
    let mut seen_trajectory_sessions: HashSet<String> = HashSet::new();
    let mut trajectories: Vec<ParsedTrajectory> = Vec::new();
    let mut trajectory_index: HashMap<String, usize> = HashMap::new();

    for (offset, line) in reader.lines().enumerate() {
        let line_no = first_line_no + offset + 1;
        let line = line.map_err(|err| anyhow!("line {line_no}: read failed: {err}"))?;
        if line.trim().is_empty() {
            continue;
        }
        let record: AtifRecord = serde_json::from_str(&line)
            .map_err(|err| anyhow!("line {line_no}: invalid ATIF record: {err}"))?;
        match record {
            AtifRecord::Meta(_) => {
                bail!("line {line_no}: duplicate ATIF meta record in trajectories stream");
            }
            AtifRecord::Event(_) => {
                bail!(
                    "line {line_no}: ATIF event records are not allowed in a consolidated trajectories document"
                );
            }
            AtifRecord::Session(session_record) => {
                handle_session_record(
                    line_no,
                    session_record,
                    &mut sessions,
                    &seen_trajectory_sessions,
                )?;
            }
            AtifRecord::Trajectory(traj_record) => {
                handle_trajectory_record(
                    line_no,
                    traj_record,
                    &sessions,
                    &mut seen_trajectory_sessions,
                    &mut trajectories,
                    &mut trajectory_index,
                )?;
            }
            AtifRecord::Step(step_record) => {
                handle_step_record(line_no, step_record, &mut trajectories, &trajectory_index)?;
            }
            AtifRecord::Extension(_) => {}
        }
    }

    Ok(ParsedAtifDocument { sessions, trajectories, trajectory_index })
}

fn handle_session_record(
    line_no: usize,
    session_record: SessionRecord,
    sessions: &mut HashMap<String, SessionRecord>,
    seen_trajectory_sessions: &HashSet<String>,
) -> Result<()> {
    let sid = &session_record.session_id;
    if sessions.contains_key(sid) {
        bail!("line {line_no}: duplicate ATIF session_id '{sid}'");
    }
    if seen_trajectory_sessions.contains(sid) {
        bail!("line {line_no}: ATIF session '{sid}' appeared after a trajectory referencing it");
    }
    validate_opt_timestamp(
        line_no,
        "session.start_time",
        session_record.session.start_time.as_deref(),
    )?;
    validate_opt_timestamp(
        line_no,
        "session.end_time",
        session_record.session.end_time.as_deref(),
    )?;
    if let Some(metrics) = session_record.session.final_metrics.as_ref() {
        validate_final_metrics(line_no, "session.final_metrics", metrics)?;
    }
    sessions.insert(session_record.session_id.clone(), session_record);
    Ok(())
}

fn handle_trajectory_record(
    line_no: usize,
    traj_record: TrajectoryRecord,
    sessions: &HashMap<String, SessionRecord>,
    seen_trajectory_sessions: &mut HashSet<String>,
    trajectories: &mut Vec<ParsedTrajectory>,
    trajectory_index: &mut HashMap<String, usize>,
) -> Result<()> {
    let tid = &traj_record.trajectory_id;
    if trajectory_index.contains_key(tid) {
        bail!("line {line_no}: duplicate ATIF trajectory_id '{tid}'");
    }
    if let Some(sid) = traj_record.session_id.as_deref() {
        seen_trajectory_sessions.insert(sid.to_owned());
        if !sessions.is_empty() && !sessions.contains_key(sid) {
            bail!(
                "line {line_no}: ATIF trajectory '{tid}' references undeclared session_id '{sid}'"
            );
        }
    }
    let traj = &traj_record.trajectory;
    validate_opt_timestamp(line_no, "trajectory.start_time", traj.start_time.as_deref())?;
    validate_opt_timestamp(line_no, "trajectory.end_time", traj.end_time.as_deref())?;
    if let Some(metrics) = traj.final_metrics.as_ref() {
        validate_final_metrics(line_no, "trajectory.final_metrics", metrics)?;
    }
    if traj.step_count == Some(0) && traj.first_step_id.is_some() {
        bail!("line {line_no}: trajectory '{tid}' sets first_step_id while step_count is 0");
    }
    if traj.parent_steps_excluded == Some(true) {
        let valid_parent = traj
            .parent_trajectory_id
            .as_deref()
            .is_some_and(|pid| pid != tid && trajectory_index.contains_key(pid));
        if !valid_parent {
            bail!(
                "line {line_no}: delta trajectory '{tid}' requires an earlier parent_trajectory_id"
            );
        }
    }
    let next_expected_step = match traj.first_step_id {
        Some(0) => bail!("line {line_no}: trajectory '{tid}' first_step_id must be >= 1"),
        Some(first) => Some(first),
        None if traj.parent_steps_excluded == Some(true) => None,
        None => Some(1),
    };

    let idx = trajectories.len();
    trajectory_index.insert(tid.clone(), idx);
    trajectories.push(ParsedTrajectory {
        line_no,
        record: traj_record,
        steps: Vec::new(),
        next_expected_step,
    });
    Ok(())
}

fn handle_step_record(
    line_no: usize,
    step_record: StepRecord,
    trajectories: &mut [ParsedTrajectory],
    trajectory_index: &HashMap<String, usize>,
) -> Result<()> {
    let tid = &step_record.trajectory_id;
    let Some(&idx) = trajectory_index.get(tid) else {
        bail!("line {line_no}: ATIF step references undeclared trajectory_id '{tid}'");
    };
    let target = &mut trajectories[idx];
    if let (Some(step_sid), Some(traj_sid)) =
        (step_record.session_id.as_deref(), target.record.session_id.as_deref())
        && step_sid != traj_sid
    {
        bail!(
            "line {line_no}: ATIF step session_id '{step_sid}' does not match trajectory '{tid}' session_id '{traj_sid}'"
        );
    }

    let step_id = step_record.step.step_id;
    if step_id == 0 {
        bail!("line {line_no}: ATIF step_id must be >= 1 in trajectory '{tid}'");
    }
    if let Some(expected) = target.next_expected_step
        && step_id != expected
    {
        bail!(
            "line {line_no}: non-contiguous step_id in trajectory '{tid}': expected {expected}, got {step_id}"
        );
    }
    target.next_expected_step = Some(
        step_id
            .checked_add(1)
            .ok_or_else(|| anyhow!("line {line_no}: step_id overflow in trajectory '{tid}'"))?,
    );

    validate_opt_timestamp(line_no, "step.start_time", step_record.step.start_time.as_deref())?;
    validate_opt_timestamp(line_no, "step.end_time", step_record.step.end_time.as_deref())?;
    if let Some(metrics) = step_record.step.metrics.as_ref() {
        validate_step_metrics(line_no, "step.metrics", metrics)?;
    }
    for action in &step_record.step.actions {
        validate_opt_timestamp(line_no, "action.start_time", action.start_time.as_deref())?;
        validate_opt_timestamp(line_no, "action.end_time", action.end_time.as_deref())?;
        if let Some(metrics) = action.metrics.as_ref() {
            validate_step_metrics(line_no, "action.metrics", metrics)?;
        }
    }

    target.steps.push(step_record);
    Ok(())
}

fn validate_document(doc: &ParsedAtifDocument) -> Result<()> {
    for traj in &doc.trajectories {
        let tid = &traj.record.trajectory_id;
        if let Some(declared) = traj.record.trajectory.step_count {
            let actual = u64::try_from(traj.steps.len())?;
            if declared != actual {
                bail!(
                    "line {}: ATIF trajectory '{tid}' declared step_count {declared}, found {actual}",
                    traj.line_no
                );
            }
        }
        let mut visited: HashSet<&str> = HashSet::from([tid.as_str()]);
        let mut cursor = traj.record.trajectory.parent_trajectory_id.as_deref();
        while let Some(pid) = cursor {
            if !visited.insert(pid) {
                bail!("line {}: ATIF trajectory lineage cycle detected at '{tid}'", traj.line_no);
            }
            cursor = doc.trajectory_index.get(pid).and_then(|&idx| {
                doc.trajectories[idx].record.trajectory.parent_trajectory_id.as_deref()
            });
        }
    }
    Ok(())
}

fn count_session_trajectories(trajectories: &[ParsedTrajectory]) -> HashMap<String, usize> {
    let mut counts = HashMap::new();
    for traj in trajectories {
        if let Some(sid) = traj.record.session_id.as_deref() {
            *counts.entry(sid.to_owned()).or_insert(0) += 1;
        }
    }
    counts
}

fn validate_opt_timestamp(line_no: usize, field: &str, value: Option<&str>) -> Result<()> {
    if let Some(raw) = value {
        parse_rfc3339_ms(raw).map_err(|err| anyhow!("line {line_no}: invalid {field}: {err}"))?;
    }
    Ok(())
}

fn validate_step_metrics(line_no: usize, field: &str, metrics: &StepMetrics) -> Result<()> {
    InclusiveTokens::from_step_metrics(metrics)
        .validate()
        .map_err(|err| anyhow!("line {line_no}: invalid {field}: {err}"))?;
    for (idx, item) in metrics.granular.iter().enumerate() {
        InclusiveTokens::from_granular(item)
            .validate()
            .map_err(|err| anyhow!("line {line_no}: invalid {field}.granular[{idx}]: {err}"))?;
    }
    Ok(())
}

fn validate_final_metrics(line_no: usize, field: &str, metrics: &FinalMetrics) -> Result<()> {
    InclusiveTokens::from_final_metrics(metrics)
        .validate()
        .map_err(|err| anyhow!("line {line_no}: invalid {field}: {err}"))?;
    for (idx, item) in metrics.granular.iter().enumerate() {
        InclusiveTokens::from_granular(item)
            .validate()
            .map_err(|err| anyhow!("line {line_no}: invalid {field}.granular[{idx}]: {err}"))?;
    }
    Ok(())
}
