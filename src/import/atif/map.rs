use std::collections::{HashMap, HashSet};

use anyhow::{Result, anyhow};

use crate::atif::{
    EnvironmentDefinition, MetaRecord, RecallSessionExt, RecallTrajectoryExt, SessionRecord,
    Trajectory, TrajectoryLineageReason, extract_recall_extension, parse_rfc3339_ms,
};
use crate::types::{Message, ParentLink, Role, Session, SessionTopology, ThreadRole};

use super::steps::{
    InheritedUsageFilter, StepMapContext, map_steps_and_metrics, non_empty, parse_opt_ts,
};
use super::{ParsedAtifDocument, ParsedTrajectory};
use crate::import::DecodedSession;

pub(super) struct ResolvedIdentity {
    pub(super) source: String,
    pub(super) source_id: String,
    pub(super) original_session_id: Option<String>,
}

pub(super) fn resolve_all_identities(
    sessions: &HashMap<String, SessionRecord>,
    trajectories: &[ParsedTrajectory],
    session_traj_counts: &HashMap<String, usize>,
) -> Result<Vec<ResolvedIdentity>> {
    let mut out = Vec::with_capacity(trajectories.len());
    for traj in trajectories {
        let parent_session = traj.record.session_id.as_deref().and_then(|sid| sessions.get(sid));
        let traj_count = traj
            .record
            .session_id
            .as_deref()
            .and_then(|sid| session_traj_counts.get(sid).copied())
            .unwrap_or(1);
        let session_ext: Option<RecallSessionExt> = parent_session
            .and_then(|s| extract_recall_extension(s.session.extensions.as_ref()).transpose())
            .transpose()
            .map_err(|err| {
                anyhow!("line {}: invalid Recall session extension: {err}", traj.line_no)
            })?;
        let traj_ext: Option<RecallTrajectoryExt> =
            extract_recall_extension(traj.record.trajectory.extensions.as_ref()).map_err(
                |err| anyhow!("line {}: invalid Recall trajectory extension: {err}", traj.line_no),
            )?;

        let source = traj_ext
            .as_ref()
            .and_then(|ext| non_empty(ext.source.as_deref()))
            .or_else(|| session_ext.as_ref().and_then(|ext| non_empty(ext.source.as_deref())))
            .unwrap_or_else(|| map_agent_source_slug(&traj.record.trajectory.agent.name));

        let source_id = traj_ext
            .as_ref()
            .and_then(|ext| non_empty(ext.source_id.as_deref()))
            .or_else(|| {
                (traj_count == 1)
                    .then(|| {
                        session_ext.as_ref().and_then(|ext| non_empty(ext.source_id.as_deref()))
                    })
                    .flatten()
            })
            .unwrap_or_else(|| traj.record.trajectory_id.clone());

        let original_session_id = session_ext
            .as_ref()
            .and_then(|ext| non_empty(ext.session_id.as_deref()))
            .filter(|_| {
                traj_count == 1
                    || session_ext
                        .as_ref()
                        .and_then(|ext| non_empty(ext.source_id.as_deref()))
                        .is_some_and(|sid| sid == source_id)
            });

        out.push(ResolvedIdentity { source, source_id, original_session_id });
    }
    Ok(out)
}

pub(super) fn map_trajectory(
    meta: &MetaRecord,
    parent_session: Option<&SessionRecord>,
    parsed: &ParsedTrajectory,
    identity: &ResolvedIdentity,
    traj_count_for_session: usize,
    doc: &ParsedAtifDocument,
    all_identities: &[ResolvedIdentity],
) -> Result<DecodedSession> {
    let traj = &parsed.record.trajectory;
    let session_ext: Option<RecallSessionExt> = parent_session
        .and_then(|s| extract_recall_extension(s.session.extensions.as_ref()).transpose())
        .transpose()
        .map_err(|err| {
            anyhow!("line {}: invalid Recall session extension: {err}", parsed.line_no)
        })?;
    let traj_ext: Option<RecallTrajectoryExt> = extract_recall_extension(traj.extensions.as_ref())
        .map_err(|err| {
            anyhow!("line {}: invalid Recall trajectory extension: {err}", parsed.line_no)
        })?;

    let session_uuid = uuid::Uuid::new_v4().to_string();
    let started_at = resolve_started_at(meta, parent_session, parsed)?;
    let updated_at = resolve_updated_at(parent_session, parsed)?;
    let inherited_usage = build_inherited_usage_filter(parsed, doc);

    let (messages, usage_events, events) = map_steps_and_metrics(&StepMapContext {
        session_uuid: &session_uuid,
        source: &identity.source,
        trajectory_id: &parsed.record.trajectory_id,
        traj,
        parent_session,
        traj_count_for_session,
        session_ext: session_ext.as_ref(),
        steps: &parsed.steps,
        started_at,
        updated_at,
        inherited_usage: &inherited_usage,
    })?;

    let title = derive_title(
        traj.title.as_deref(),
        parent_session.and_then(|s| s.session.title.as_deref()),
        &messages,
        &parsed.record.trajectory_id,
    );

    let (directory, repo_remote, repo_slug, repo_name) =
        resolve_workspace(session_ext.as_ref(), &traj.environments);

    let topology = resolve_topology(
        identity,
        traj,
        session_ext.as_ref(),
        traj_ext.as_ref(),
        traj_count_for_session,
        &doc.trajectory_index,
        all_identities,
    );

    let owns_session_meta = traj_count_for_session == 1
        || session_ext
            .as_ref()
            .and_then(|ext| non_empty(ext.source_id.as_deref()))
            .is_some_and(|sid| sid == identity.source_id);

    let session = Session {
        id: session_uuid,
        source: identity.source.clone(),
        source_id: identity.source_id.clone(),
        title,
        directory,
        repo_remote,
        repo_slug,
        repo_name,
        started_at,
        updated_at,
        message_count: u32::try_from(messages.len())?,
        entrypoint: owns_session_meta
            .then(|| session_ext.as_ref().and_then(|e| e.entrypoint.clone()))
            .flatten(),
        custom_title: owns_session_meta
            .then(|| session_ext.as_ref().and_then(|e| e.custom_title.clone()))
            .flatten(),
        summary: owns_session_meta
            .then(|| session_ext.as_ref().and_then(|e| e.summary.clone()))
            .flatten(),
        duration_minutes: owns_session_meta
            .then(|| session_ext.as_ref().and_then(|e| e.duration_minutes))
            .flatten(),
        source_file_path: session_ext.as_ref().and_then(|e| e.source_file_path.clone()),
        is_import: true,
        locations: Vec::new(),
        alternative_versions: 0,
    };

    Ok(DecodedSession { session, messages, usage_events, events, topology })
}

fn build_inherited_usage_filter(
    parsed: &ParsedTrajectory,
    doc: &ParsedAtifDocument,
) -> InheritedUsageFilter {
    let traj = &parsed.record.trajectory;
    let in_file_trajectories: HashSet<String> = doc.trajectory_index.keys().cloned().collect();
    let is_delta = traj.parent_steps_excluded == Some(true);
    let is_fresh_context_reason = matches!(
        traj.parent_reason,
        Some(TrajectoryLineageReason::Subagent | TrajectoryLineageReason::Compaction)
    );
    let in_file_parent = traj
        .parent_trajectory_id
        .as_deref()
        .filter(|pid| *pid != parsed.record.trajectory_id.as_str())
        .and_then(|pid| doc.trajectory_index.get(pid).copied());

    let Some(parent_idx) = in_file_parent.filter(|_| !is_delta && !is_fresh_context_reason) else {
        return InheritedUsageFilter {
            is_full_mode_child: false,
            skip_step_id_through: None,
            parent_response_ids: HashSet::new(),
            in_file_trajectories,
        };
    };

    let skip_step_id_through = traj.parent_step_id;
    let mut parent_response_ids = HashSet::new();
    if skip_step_id_through.is_none() {
        let mut visited = HashSet::from([parsed.record.trajectory_id.as_str()]);
        let mut cursor = Some(parent_idx);
        while let Some(idx) = cursor {
            let ancestor = &doc.trajectories[idx];
            if !visited.insert(ancestor.record.trajectory_id.as_str()) {
                break;
            }
            for step_record in &ancestor.steps {
                if let Some(response_id) = step_record
                    .step
                    .metrics
                    .as_ref()
                    .and_then(|m| non_empty(m.response_id.as_deref()))
                {
                    parent_response_ids.insert(response_id);
                }
            }
            cursor = ancestor
                .record
                .trajectory
                .parent_trajectory_id
                .as_deref()
                .and_then(|pid| doc.trajectory_index.get(pid).copied());
        }
    }

    InheritedUsageFilter {
        is_full_mode_child: true,
        skip_step_id_through,
        parent_response_ids,
        in_file_trajectories,
    }
}

fn resolve_started_at(
    meta: &MetaRecord,
    parent_session: Option<&SessionRecord>,
    parsed: &ParsedTrajectory,
) -> Result<i64> {
    if let Some(ts) = parse_opt_ts(parsed.record.trajectory.start_time.as_deref())? {
        return Ok(ts);
    }
    if let Some(ts) = parent_session
        .and_then(|s| s.session.start_time.as_deref())
        .map(parse_rfc3339_ms)
        .transpose()?
    {
        return Ok(ts);
    }
    let mut earliest: Option<i64> = None;
    for step_record in &parsed.steps {
        for raw in [step_record.step.start_time.as_deref(), step_record.step.end_time.as_deref()] {
            if let Some(ts) = parse_opt_ts(raw)? {
                earliest = Some(earliest.map_or(ts, |prev| prev.min(ts)));
            }
        }
    }
    if let Some(ts) = earliest {
        return Ok(ts);
    }
    if let Some(ts) = parse_opt_ts(meta.meta.create_time.as_deref())? {
        return Ok(ts);
    }
    Ok(0)
}

fn resolve_updated_at(
    parent_session: Option<&SessionRecord>,
    parsed: &ParsedTrajectory,
) -> Result<Option<i64>> {
    if let Some(ts) = parse_opt_ts(parsed.record.trajectory.end_time.as_deref())? {
        return Ok(Some(ts));
    }
    let mut latest: Option<i64> = None;
    for step_record in &parsed.steps {
        for raw in [step_record.step.end_time.as_deref(), step_record.step.start_time.as_deref()] {
            if let Some(ts) = parse_opt_ts(raw)? {
                latest = Some(latest.map_or(ts, |prev| prev.max(ts)));
            }
        }
    }
    if latest.is_some() {
        return Ok(latest);
    }
    parse_opt_ts(parent_session.and_then(|s| s.session.end_time.as_deref()))
}

fn derive_title(
    traj_title: Option<&str>,
    session_title: Option<&str>,
    messages: &[Message],
    trajectory_id: &str,
) -> String {
    if let Some(title) = non_empty(traj_title) {
        return title;
    }
    if let Some(title) = non_empty(session_title) {
        return title;
    }
    let user_first_lines: Vec<&str> = messages
        .iter()
        .filter(|msg| msg.role == Role::User)
        .filter_map(|msg| msg.content.lines().map(str::trim).find(|line| !line.is_empty()))
        .collect();
    if !user_first_lines.is_empty() {
        let derived = crate::utils::title_from_user_messages(&user_first_lines);
        if derived != "Untitled" {
            return derived;
        }
    }
    trajectory_id.to_owned()
}

fn resolve_workspace(
    session_ext: Option<&RecallSessionExt>,
    environments: &[EnvironmentDefinition],
) -> (Option<String>, Option<String>, Option<String>, Option<String>) {
    let directory = session_ext
        .and_then(|ext| non_empty(ext.directory.as_deref()))
        .or_else(|| environments.iter().find_map(|env| non_empty(env.cwd.as_deref())))
        .or_else(|| {
            environments
                .iter()
                .find_map(|env| env.vcs.as_ref().and_then(|vcs| non_empty(vcs.root_dir.as_deref())))
        });

    let mut repo_remote = session_ext.and_then(|ext| non_empty(ext.repo_remote.as_deref()));
    let mut repo_slug = session_ext.and_then(|ext| non_empty(ext.repo_slug.as_deref()));
    let mut repo_name = session_ext.and_then(|ext| non_empty(ext.repo_name.as_deref()));

    if repo_remote.is_none()
        && let Some(uri) = environments
            .iter()
            .find_map(|env| env.vcs.as_ref().and_then(|vcs| non_empty(vcs.repo_uri.as_deref())))
    {
        if let Some(identity) = crate::repo_identity::normalize_remote_url(&uri) {
            repo_remote = Some(identity.remote);
            if repo_slug.is_none() {
                repo_slug = Some(identity.slug);
            }
            if repo_name.is_none() {
                repo_name = Some(identity.name);
            }
        } else {
            repo_remote = Some(uri);
        }
    } else if let Some(remote) = repo_remote.as_deref()
        && (repo_slug.is_none() || repo_name.is_none())
        && let Some(identity) = crate::repo_identity::normalize_remote_url(remote)
    {
        if repo_slug.is_none() {
            repo_slug = Some(identity.slug);
        }
        if repo_name.is_none() {
            repo_name = Some(identity.name);
        }
    }

    (directory, repo_remote, repo_slug, repo_name)
}

fn resolve_topology(
    identity: &ResolvedIdentity,
    traj: &Trajectory,
    session_ext: Option<&RecallSessionExt>,
    traj_ext: Option<&RecallTrajectoryExt>,
    traj_count_for_session: usize,
    trajectory_index: &HashMap<String, usize>,
    all_identities: &[ResolvedIdentity],
) -> SessionTopology {
    let thread_role = traj_ext
        .and_then(|ext| ext.thread_role)
        .or_else(|| {
            (traj.parent_reason == Some(TrajectoryLineageReason::Subagent))
                .then_some(ThreadRole::Subagent)
        })
        .or_else(|| {
            (traj_count_for_session == 1).then(|| session_ext.and_then(|e| e.thread_role)).flatten()
        });

    let mut parents: Vec<ParentLink> = if traj_count_for_session == 1 {
        session_ext
            .map_or_default(|ext| ext.parents.iter().cloned().map(ParentLink::from).collect())
    } else {
        Vec::new()
    };

    let traj_parent_action_id = non_empty(traj.parent_action_id.as_deref());
    if parents.is_empty()
        && let Some(parent_tid) = non_empty(traj.parent_trajectory_id.as_deref())
        && let Some(relation) =
            traj.parent_reason.as_ref().and_then(TrajectoryLineageReason::to_parent_relation)
    {
        let (parent_source, parent_source_id) = trajectory_index.get(&parent_tid).map_or_else(
            || (identity.source.clone(), parent_tid),
            |&idx| (all_identities[idx].source.clone(), all_identities[idx].source_id.clone()),
        );
        parents.push(
            ParentLink::new(relation, parent_source, parent_source_id)
                .with_parent_action_id(traj_parent_action_id),
        );
    } else if let Some(action_id) = traj_parent_action_id {
        let target_idx = parents
            .iter()
            .position(|link| link.relation == crate::types::ParentRelation::Spawn)
            .or_else(|| (!parents.is_empty()).then_some(0));
        if let Some(idx) = target_idx
            && parents[idx].parent_action_id.is_none()
        {
            parents[idx].parent_action_id = Some(action_id);
        }
    }

    SessionTopology { thread_role, parents }
}

pub(super) fn map_agent_source_slug(agent_name: &str) -> String {
    let trimmed = agent_name.trim();
    if trimmed.is_empty() {
        return "atif".to_owned();
    }
    let adapters = crate::adapters::source_labels();
    if let Some((id, _)) = adapters.iter().find(|(id, _)| id.eq_ignore_ascii_case(trimmed)) {
        return id.clone();
    }
    if let Some((id, _)) = adapters.iter().find(|(_, label)| label.eq_ignore_ascii_case(trimmed)) {
        return id.clone();
    }
    let sanitized = sanitize_ascii_kebab(trimmed);
    if let Some((id, _)) = adapters.iter().find(|(id, label)| {
        id.eq_ignore_ascii_case(&sanitized) || sanitize_ascii_kebab(label) == sanitized
    }) {
        return id.clone();
    }
    if sanitized.is_empty() { "atif".to_owned() } else { sanitized }
}

fn sanitize_ascii_kebab(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut pending_dash = false;
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() {
            if pending_dash && !out.is_empty() {
                out.push('-');
            }
            out.push(ch.to_ascii_lowercase());
            pending_dash = false;
        } else {
            pending_dash = true;
        }
    }
    out
}
