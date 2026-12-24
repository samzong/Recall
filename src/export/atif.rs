use std::io::{BufWriter, Seek, Write};

use anyhow::Result;

use super::stream::visit_export_messages;
use super::{ExportOptions, ExportTransform, RECORD_SCHEMA_VERSION, visit_export_sessions};
use crate::atif::{
    ATIF_SCHEMA_VERSION, AgentMetadata, AtifRecord, DocumentMeta, DocumentType,
    EnvironmentDefinition, FinalMetrics, JsonObject, MetaRecord, ModifiedFieldsMap, RecallMetaExt,
    RecallParentLink, RecallSessionExt, RecallTrajectoryExt, Session as AtifSession, SessionRecord,
    Trajectory, TrajectoryLineageReason, TrajectoryRecord, VcsMetadata, format_rfc3339_utc,
    insert_recall_extension,
};
use crate::db::store::Store;
use crate::types::{ParentLink, ParentRelation, Session};

mod actions;
mod compaction;
mod shaping;
mod steps;
mod usage;

use shaping::ShapedTracker;
use steps::build_steps;

pub(crate) fn write_atif_v2<W: Write>(
    store: &Store,
    options: &ExportOptions,
    mut writer: W,
    reject_secrets: bool,
    transform: ExportTransform,
) -> Result<()> {
    let snapshot = store.conn.unchecked_transaction()?;
    let mut spool = BufWriter::new(tempfile::tempfile()?);

    let mut meta_ext = None;
    insert_recall_extension(
        &mut meta_ext,
        &RecallMetaExt {
            exporter: Some("recall".to_owned()),
            recall_version: Some(env!("CARGO_PKG_VERSION").to_owned()),
            fidelity: Some("index".to_owned()),
        },
    )?;
    write_record(
        &mut spool,
        &AtifRecord::Meta(MetaRecord {
            meta: DocumentMeta {
                schema_version: ATIF_SCHEMA_VERSION.to_owned(),
                document_type: DocumentType::Trajectories,
                create_time: None,
                manifest: None,
                extensions: meta_ext,
            },
        }),
    )?;

    visit_export_sessions(store, options, |session| {
        write_session_trajectories(store, &mut spool, &session, reject_secrets, transform)
    })?;

    spool.flush()?;
    snapshot.commit()?;
    let mut file = spool.into_inner()?;
    file.rewind()?;
    std::io::copy(&mut file, &mut writer)?;
    Ok(())
}

fn write_session_trajectories(
    store: &Store,
    writer: &mut impl Write,
    session: &Session,
    reject_secrets: bool,
    transform: ExportTransform,
) -> Result<()> {
    let mut messages = Vec::new();
    visit_export_messages(store, &session.id, |message| {
        messages.push(message);
        Ok(())
    })?;
    let usage_events = store.list_usage_events_for_session(&session.id)?;
    let events = store.list_session_events_for_session(&session.id)?;
    if reject_secrets {
        crate::share::secrets::refuse(
            &crate::share::secrets::scan_session(session, &messages, &events, None),
            None,
        )?;
    }

    let topology = store.session_topology(&session.id)?;
    let team_meta = store.team_meta(&session.id)?;
    let raw_observations = store.git_observations(&session.id)?;
    let tracker = ShapedTracker::new(transform, session.directory.as_deref());

    let mut traj_mods = ModifiedFieldsMap::new();
    let shaped_title = tracker.shape_string(&session.title, &mut traj_mods, "title");
    let shaped_custom_title =
        tracker.shape_opt_string(session.custom_title.as_deref(), &mut traj_mods, "extensions");
    let shaped_summary =
        tracker.shape_opt_string(session.summary.as_deref(), &mut traj_mods, "extensions");
    let shaped_directory = tracker.metadata_directory(
        session.directory.clone(),
        session.repo_name.as_deref(),
        &mut traj_mods,
        "environments",
    );
    let shaped_source_file_path = tracker.shape_source_file_path(
        session.source_file_path.as_deref(),
        &mut traj_mods,
        "extensions",
    );
    let shaped_repo_remote =
        tracker.shape_opt_string(session.repo_remote.as_deref(), &mut traj_mods, "environments");
    let shaped_git_branch =
        tracker.shape_opt_string(team_meta.git_branch.as_deref(), &mut traj_mods, "environments");
    let shaped_observations = shape_git_observations(&raw_observations, &tracker, &mut traj_mods)?;

    let built = build_steps(session, messages, usage_events, events, &tracker)?;
    let step_count = built.records.len() as u64;
    let first_step_id = (step_count > 0).then_some(1);

    let start_time = format_rfc3339_utc(session.started_at).ok();
    let end_ms = session.updated_at.filter(|&end| end >= session.started_at);
    let end_time = end_ms.and_then(|ms| format_rfc3339_utc(ms).ok());
    let total_duration_ms = end_ms
        .map(|end| (end - session.started_at) as f64)
        .or_else(|| session.duration_minutes.map(|mins| f64::from(mins) * 60_000.0));

    let final_metrics = if built.total_llm_calls > 0 {
        Some(built.total_tokens.to_final_metrics(
            Some(step_count),
            Some(built.total_llm_calls),
            total_duration_ms,
        )?)
    } else if step_count > 0 || total_duration_ms.is_some() {
        Some(FinalMetrics {
            total_steps: Some(step_count),
            total_duration_ms,
            ..FinalMetrics::default()
        })
    } else {
        None
    };

    let mut session_ext = None;
    insert_recall_extension(
        &mut session_ext,
        &RecallSessionExt {
            session_id: Some(session.id.clone()),
            source: Some(session.source.clone()),
            source_id: Some(session.source_id.clone()),
            directory: shaped_directory.clone(),
            repo_remote: shaped_repo_remote.clone(),
            repo_slug: session.repo_slug.clone(),
            repo_name: session.repo_name.clone(),
            entrypoint: session.entrypoint.clone(),
            custom_title: shaped_custom_title,
            summary: shaped_summary,
            duration_minutes: session.duration_minutes,
            source_file_path: shaped_source_file_path,
            local_only: team_meta.team_retracted.then_some(true),
            thread_role: topology.thread_role,
            parents: topology.parents.iter().map(RecallParentLink::from).collect(),
        },
    )?;

    let title_opt = (!shaped_title.is_empty()).then_some(shaped_title);
    let session_record = AtifRecord::Session(SessionRecord {
        session_id: session.id.clone(),
        session: AtifSession {
            title: title_opt.clone(),
            principal: None,
            start_time: start_time.clone(),
            end_time: end_time.clone(),
            final_metrics: final_metrics.clone(),
            tags: Vec::new(),
            extensions: session_ext,
        },
    });

    let environments = build_environments(
        shaped_directory,
        shaped_repo_remote,
        shaped_git_branch.clone(),
        team_meta.head_commit.clone(),
    );
    let lineage = resolve_lineage(store, session, &topology.parents)?;

    let mut traj_ext = None;
    insert_recall_extension(
        &mut traj_ext,
        &RecallTrajectoryExt {
            source: Some(session.source.clone()),
            source_id: Some(session.source_id.clone()),
            thread_role: topology.thread_role,
            git_branch: shaped_git_branch,
            head_commit: team_meta.head_commit,
            git_observations: shaped_observations,
            schema_version: Some(RECORD_SCHEMA_VERSION),
        },
    )?;

    let agent_name = if session.source.trim().is_empty() {
        "unknown".to_owned()
    } else {
        session.source.clone()
    };
    let trajectory_record = AtifRecord::Trajectory(TrajectoryRecord {
        session_id: Some(session.id.clone()),
        trajectory_id: session.id.clone(),
        trajectory: Trajectory {
            parent_trajectory_id: lineage.parent_trajectory_id,
            parent_reason: lineage.parent_reason,
            parent_event_id: None,
            parent_action_id: lineage.parent_action_id,
            parent_step_id: None,
            parent_steps_excluded: None,
            ancestor_trajectory_ids: Vec::new(),
            child_trajectory_ids: Vec::new(),
            trajectory_depth: lineage.trajectory_depth,
            version: None,
            title: title_opt,
            principal: None,
            status: None,
            error: None,
            start_time,
            end_time,
            agent: AgentMetadata {
                name: agent_name,
                version: None,
                role: topology.thread_role.map(|role| role.as_str().to_owned()),
                identifier: None,
                model: built.primary_model,
                system_instructions: None,
                skills: Vec::new(),
                mcp_servers: Vec::new(),
                subagents: Vec::new(),
                tools: Vec::new(),
                modified_fields: None,
                extensions: None,
            },
            environments,
            step_count: Some(step_count),
            first_step_id,
            final_metrics,
            tags: Vec::new(),
            notes: None,
            modified_fields: (!traj_mods.is_empty()).then_some(traj_mods),
            extensions: traj_ext,
        },
    });

    if reject_secrets {
        scan_record(&session.id, &session_record)?;
        scan_record(&session.id, &trajectory_record)?;
    }
    write_record(writer, &session_record)?;
    write_record(writer, &trajectory_record)?;
    for step_record in built.records {
        let record = AtifRecord::Step(step_record);
        if reject_secrets {
            scan_record(&session.id, &record)?;
        }
        write_record(writer, &record)?;
    }
    Ok(())
}

fn build_environments(
    directory: Option<String>,
    repo_remote: Option<String>,
    git_branch: Option<String>,
    head_commit: Option<String>,
) -> Vec<EnvironmentDefinition> {
    let has_vcs = repo_remote.is_some() || git_branch.is_some() || head_commit.is_some();
    if !has_vcs && directory.is_none() {
        return Vec::new();
    }
    let vcs = has_vcs.then(|| VcsMetadata {
        system: Some("git".to_owned()),
        repo_uri: repo_remote,
        root_dir: directory.clone(),
        branch: git_branch,
        commit: head_commit,
        dirty: None,
        diff: None,
        extensions: None,
    });
    vec![EnvironmentDefinition { cwd: directory, vcs, ..EnvironmentDefinition::default() }]
}

struct ResolvedLineage {
    parent_trajectory_id: Option<String>,
    parent_reason: Option<TrajectoryLineageReason>,
    parent_action_id: Option<String>,
    trajectory_depth: Option<u64>,
}

fn resolve_lineage(
    store: &Store,
    session: &Session,
    parents: &[ParentLink],
) -> Result<ResolvedLineage> {
    let primary_parent = parents
        .iter()
        .find(|link| link.relation == ParentRelation::Spawn)
        .or_else(|| parents.first());
    let Some(link) = primary_parent else {
        return Ok(ResolvedLineage {
            parent_trajectory_id: None,
            parent_reason: None,
            parent_action_id: None,
            trajectory_depth: Some(0),
        });
    };
    let resolved_id = store
        .resolve_parent(&session.id, link)?
        .map(|parent| parent.id)
        .filter(|id| !id.is_empty() && id != &session.id);
    let Some(parent_id) = resolved_id else {
        return Ok(ResolvedLineage {
            parent_trajectory_id: None,
            parent_reason: None,
            parent_action_id: None,
            trajectory_depth: None,
        });
    };
    let parent_action_id =
        match link.parent_action_id.as_deref().map(str::trim).filter(|id| !id.is_empty()) {
            Some(action_id) if store.session_has_action_id(&parent_id, action_id)? => {
                Some(action_id.to_owned())
            }
            _ => None,
        };
    Ok(ResolvedLineage {
        parent_trajectory_id: Some(parent_id),
        parent_reason: Some(TrajectoryLineageReason::from_parent_relation(link.relation)),
        parent_action_id,
        trajectory_depth: None,
    })
}

fn shape_git_observations(
    raw: &[crate::git_observations::GitCommandObservation],
    tracker: &ShapedTracker,
    mods: &mut ModifiedFieldsMap,
) -> Result<Vec<JsonObject>> {
    let mut objects = Vec::with_capacity(raw.len());
    for observation in raw {
        let mut shaped = observation.clone();
        if tracker.transform().shapes_records() {
            shaped.branch = tracker.shape_opt_string(shaped.branch.as_deref(), mods, "extensions");
        }
        if let serde_json::Value::Object(map) = serde_json::to_value(shaped)? {
            objects.push(map);
        }
    }
    Ok(objects)
}

fn scan_record(session_id: &str, record: &AtifRecord) -> Result<()> {
    crate::share::secrets::refuse(
        &crate::share::secrets::scan_json_output(session_id, &serde_json::to_value(record)?),
        None,
    )
}

fn write_record(writer: &mut impl Write, record: &AtifRecord) -> Result<()> {
    serde_json::to_writer(&mut *writer, record)?;
    writer.write_all(b"\n")?;
    Ok(())
}
