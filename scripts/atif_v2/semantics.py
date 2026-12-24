import json
from pathlib import Path

from atif_v2.checks import (
    RECALL_EXTENSION_KEY,
    check_canonical_recursive,
    check_content_parts,
    check_environments,
    check_final_metrics_inclusive,
    check_int32_field,
    check_recall_extension,
    check_step_metrics_inclusive,
    check_time_order,
)
from atif_v2.schema_validator import (
    SchemaRegistry,
    is_json_int,
    parse_rfc3339_ns,
    reject_non_finite_constant,
)


TRAJECTORY_ALLOWED_TYPES = frozenset({"session", "trajectory", "step", "extension"})


def validate_trajectories_lines(lines, registry=None, single_session=False, warnings=None):
    if registry is None:
        registry = SchemaRegistry.load()
    errors = []
    if warnings is None:
        warnings = []
    if not lines:
        return ["line 1: invalid-document-framing: empty ATIF document"]

    declared_sessions = set()
    trajectory_order = []
    trajectories = {}
    step_counts = {}
    next_expected_step = {}
    last_step_start_ns = {}
    trajectory_action_ids = {}
    trajectory_step_ids = {}
    seen_trajectory_sessions = set()

    for idx, raw_line in enumerate(lines):
        line_no = idx + 1
        line = raw_line.rstrip("\r\n")
        if not line:
            errors.append(f"line {line_no}: invalid-document-framing: empty line in NDJSON stream")
            continue
        try:
            record = json.loads(line, parse_constant=reject_non_finite_constant)
        except ValueError as exc:
            errors.append(f"line {line_no}: invalid-json: {exc}")
            continue
        if not isinstance(record, dict):
            errors.append(
                f"line {line_no}: invalid-document-framing: top-level record must be JSON object"
            )
            continue

        errors.extend(
            registry.validate(
                "atif-record.schema.json",
                registry.schemas["atif-record.schema.json"],
                record,
                f"line {line_no}",
            )
        )

        record_type = record.get("type")
        if line_no == 1:
            if record_type != "meta":
                errors.append(
                    f"line 1: invalid-meta-header: first record must have type='meta', got {record_type!r}"
                )
                continue
            _check_meta_header(record.get("meta"), errors, warnings)
            continue

        if record_type == "meta":
            errors.append(f"line {line_no}: invalid-meta-header: duplicate meta record after line 1")
            continue
        if not isinstance(record_type, str) or record_type not in TRAJECTORY_ALLOWED_TYPES:
            errors.append(
                f"line {line_no}: invalid-record-type: record type {record_type!r} not allowed in trajectories document"
            )
            continue

        if record_type == "session":
            session_id = record.get("session_id")
            if isinstance(session_id, str):
                if session_id in declared_sessions:
                    errors.append(
                        f"line {line_no}: duplicate-record-id: duplicate session_id '{session_id}'"
                    )
                elif session_id in seen_trajectory_sessions:
                    errors.append(
                        f"line {line_no}: session-after-trajectory: session '{session_id}' appeared after trajectory"
                    )
                else:
                    declared_sessions.add(session_id)
            session_obj = record.get("session")
            if isinstance(session_obj, dict):
                check_time_order(session_obj, f"line {line_no}.session", warnings)
                check_final_metrics_inclusive(
                    session_obj.get("final_metrics"), f"line {line_no}.session.final_metrics", errors
                )
                check_recall_extension(
                    session_obj.get("extensions"), "session", f"line {line_no}.session", errors
                )

        elif record_type == "trajectory":
            traj_id = record.get("trajectory_id")
            sess_id = record.get("session_id")
            if isinstance(sess_id, str):
                seen_trajectory_sessions.add(sess_id)
                if sess_id not in declared_sessions:
                    errors.append(
                        f"line {line_no}: invalid-envelope-id: trajectory '{traj_id}' references undeclared session_id '{sess_id}'"
                    )
            elif declared_sessions:
                errors.append(
                    f"line {line_no}: invalid-envelope-id: trajectory '{traj_id}' missing session_id"
                )
            traj_obj = record.get("trajectory")
            if isinstance(traj_id, str):
                if traj_id in trajectories:
                    errors.append(
                        f"line {line_no}: duplicate-record-id: duplicate trajectory_id '{traj_id}'"
                    )
                else:
                    trajectory_order.append(traj_id)
                    trajectories[traj_id] = {
                        "line": line_no,
                        "session_id": sess_id,
                        "trajectory": traj_obj if isinstance(traj_obj, dict) else {},
                    }
                    step_counts[traj_id] = 0
                    trajectory_action_ids[traj_id] = set()
                    trajectory_step_ids[traj_id] = set()
                    first_step_id = traj_obj.get("first_step_id") if isinstance(traj_obj, dict) else None
                    is_delta = isinstance(traj_obj, dict) and traj_obj.get("parent_steps_excluded") is True
                    if is_json_int(first_step_id):
                        next_expected_step[traj_id] = first_step_id
                    elif is_delta:
                        next_expected_step[traj_id] = None
                    else:
                        next_expected_step[traj_id] = 1
            if isinstance(traj_obj, dict):
                check_time_order(traj_obj, f"line {line_no}.trajectory", warnings)
                _check_trajectory_int32_fields(traj_obj, f"line {line_no}.trajectory", errors)
                check_final_metrics_inclusive(
                    traj_obj.get("final_metrics"), f"line {line_no}.trajectory.final_metrics", errors
                )
                check_environments(
                    traj_obj.get("environments"), f"line {line_no}.trajectory.environments", errors
                )
                check_recall_extension(
                    traj_obj.get("extensions"), "trajectory", f"line {line_no}.trajectory", errors
                )
                if traj_obj.get("step_count") == 0 and "first_step_id" in traj_obj:
                    errors.append(
                        f"line {line_no}: step-count-mismatch: first_step_id must be omitted when step_count == 0"
                    )
                parent_id = traj_obj.get("parent_trajectory_id")
                _check_root_lineage(traj_obj, traj_id, line_no, errors)
                if traj_obj.get("parent_action_id") is not None and not parent_id:
                    errors.append(
                        f"line {line_no}: invalid-envelope-id: parent_action_id requires parent_trajectory_id"
                    )
                if traj_obj.get("parent_steps_excluded") is True:
                    if not isinstance(parent_id, str) or parent_id not in trajectories or parent_id == traj_id:
                        errors.append(
                            f"line {line_no}: missing-delta-parent: parent_steps_excluded=true requires an earlier trajectory '{parent_id}'"
                        )

        elif record_type == "step":
            traj_id = record.get("trajectory_id")
            sess_id = record.get("session_id")
            if not isinstance(traj_id, str) or traj_id not in trajectories:
                errors.append(
                    f"line {line_no}: step-before-trajectory: step references unknown trajectory_id '{traj_id}'"
                )
                continue
            parent_sess_id = trajectories[traj_id]["session_id"]
            if sess_id is not None and parent_sess_id is not None and sess_id != parent_sess_id:
                errors.append(
                    f"line {line_no}: invalid-envelope-id: step session_id '{sess_id}' mismatches trajectory session_id '{parent_sess_id}'"
                )
            step_obj = record.get("step")
            if not isinstance(step_obj, dict):
                continue
            step_id = step_obj.get("step_id")
            check_int32_field(step_obj, "step_id", f"line {line_no}.step", errors)
            expected = next_expected_step[traj_id]
            if is_json_int(step_id):
                if expected is not None and step_id != expected:
                    errors.append(
                        f"line {line_no}: non-contiguous-step-id: trajectory '{traj_id}' expected step_id {expected}, got {step_id}"
                    )
                trajectory_step_ids[traj_id].add(step_id)
                next_expected_step[traj_id] = step_id + 1
            step_counts[traj_id] += 1

            check_time_order(step_obj, f"line {line_no}.step", warnings)
            start_raw = step_obj.get("start_time")
            if isinstance(start_raw, str):
                start_ns = parse_rfc3339_ns(start_raw)
                if start_ns is not None:
                    prev_ns = last_step_start_ns.get(traj_id)
                    if prev_ns is not None and start_ns < prev_ns:
                        warnings.append(
                            f"line {line_no}: chronology-inversion: step start_time ({start_raw}) precedes earlier step in trajectory '{traj_id}'"
                        )
                    last_step_start_ns[traj_id] = start_ns

            check_step_metrics_inclusive(step_obj.get("metrics"), f"line {line_no}.step.metrics", errors)
            check_recall_extension(step_obj.get("extensions"), "step", f"line {line_no}.step", errors)

            step_action_ids = set()
            actions = step_obj.get("actions")
            if isinstance(actions, list):
                for a_idx, action in enumerate(actions):
                    if not isinstance(action, dict):
                        continue
                    action_path = f"line {line_no}.step.actions[{a_idx}]"
                    action_id = action.get("action_id")
                    if isinstance(action_id, str):
                        if action_id in step_action_ids or action_id in trajectory_action_ids[traj_id]:
                            errors.append(
                                f"{action_path}: duplicate-action-id: duplicate action_id '{action_id}' in trajectory '{traj_id}'"
                            )
                        step_action_ids.add(action_id)
                        trajectory_action_ids[traj_id].add(action_id)
                    check_time_order(action, action_path, warnings)
                    check_step_metrics_inclusive(action.get("metrics"), f"{action_path}.metrics", errors)
                    check_canonical_recursive(action.get("canonical"), f"{action_path}.canonical", errors)
                    check_recall_extension(action.get("extensions"), "action", action_path, errors)
                    check_content_parts(action.get("output"), set(), f"{action_path}.output", errors)

            check_content_parts(step_obj.get("content"), step_action_ids, f"line {line_no}.step.content", errors)

        elif record_type == "extension":
            ext_payload = record.get("extension")
            if isinstance(ext_payload, dict) and ext_payload.get("namespace") == RECALL_EXTENSION_KEY:
                check_recall_extension(
                    {RECALL_EXTENSION_KEY: ext_payload.get("data")},
                    "extension",
                    f"line {line_no}.extension",
                    errors,
                )

    _check_document_totals(
        declared_sessions,
        single_session,
        trajectory_order,
        trajectories,
        step_counts,
        trajectory_action_ids,
        trajectory_step_ids,
        errors,
    )
    return errors


def _check_trajectory_int32_fields(traj_obj, path, errors):
    for key in ("first_step_id", "parent_step_id", "trajectory_depth", "step_count"):
        check_int32_field(traj_obj, key, path, errors)


def _check_root_lineage(traj_obj, traj_id, line_no, errors):
    if traj_obj.get("parent_trajectory_id") is not None:
        return
    ancestors = traj_obj.get("ancestor_trajectory_ids")
    if isinstance(ancestors, list) and ancestors:
        errors.append(
            f"line {line_no}: recall-root-contradictory-lineage: root trajectory '{traj_id}' must have empty ancestor_trajectory_ids"
        )
    depth = traj_obj.get("trajectory_depth")
    if is_json_int(depth) and depth != 0:
        errors.append(
            f"line {line_no}: recall-root-contradictory-lineage: root trajectory '{traj_id}' must have trajectory_depth 0, got {depth}"
        )


def _check_meta_header(meta, errors, warnings):
    if not isinstance(meta, dict):
        return
    if meta.get("schema_version") != "ATIF-v2.0":
        errors.append(
            f"line 1: invalid-schema-version: expected 'ATIF-v2.0', got {meta.get('schema_version')!r}"
        )
    if meta.get("document_type") != "trajectories":
        errors.append(
            f"line 1: invalid-record-type: expected document_type='trajectories', got {meta.get('document_type')!r}"
        )
    check_recall_extension(meta.get("extensions"), "meta", "line 1.meta", errors)
    manifest = meta.get("manifest")
    if isinstance(manifest, dict):
        manifest_sessions = manifest.get("sessions")
        if isinstance(manifest_sessions, list):
            for m_idx, m_sess in enumerate(manifest_sessions):
                if isinstance(m_sess, dict) and isinstance(m_sess.get("session"), dict):
                    check_final_metrics_inclusive(
                        m_sess["session"].get("final_metrics"),
                        f"line 1.meta.manifest.sessions[{m_idx}].session.final_metrics",
                        errors,
                    )
                    check_time_order(
                        m_sess["session"],
                        f"line 1.meta.manifest.sessions[{m_idx}].session",
                        warnings,
                    )
        manifest_trajectories = manifest.get("trajectories")
        if isinstance(manifest_trajectories, list):
            for m_idx, m_traj in enumerate(manifest_trajectories):
                if isinstance(m_traj, dict) and isinstance(m_traj.get("trajectory"), dict):
                    _check_trajectory_int32_fields(
                        m_traj["trajectory"],
                        f"line 1.meta.manifest.trajectories[{m_idx}].trajectory",
                        errors,
                    )
                    check_final_metrics_inclusive(
                        m_traj["trajectory"].get("final_metrics"),
                        f"line 1.meta.manifest.trajectories[{m_idx}].trajectory.final_metrics",
                        errors,
                    )
                    check_time_order(
                        m_traj["trajectory"],
                        f"line 1.meta.manifest.trajectories[{m_idx}].trajectory",
                        warnings,
                    )


def _check_document_totals(
    declared_sessions,
    single_session,
    trajectory_order,
    trajectories,
    step_counts,
    trajectory_action_ids,
    trajectory_step_ids,
    errors,
):
    if single_session and len(declared_sessions) != 1:
        errors.append(
            f"document must contain exactly one session record, got {len(declared_sessions)}"
        )

    for traj_id in trajectory_order:
        info = trajectories[traj_id]
        traj_obj = info["trajectory"]
        line_no = info["line"]
        declared_count = traj_obj.get("step_count")
        actual_count = step_counts[traj_id]
        if is_json_int(declared_count) and declared_count != actual_count:
            errors.append(
                f"line {line_no}: step-count-mismatch: trajectory '{traj_id}' declared step_count={declared_count}, found {actual_count}"
            )
        visited = {traj_id}
        cursor = traj_obj.get("parent_trajectory_id")
        while isinstance(cursor, str) and cursor in trajectories:
            if cursor in visited:
                errors.append(
                    f"line {line_no}: lineage-cycle: cycle detected from trajectory '{traj_id}'"
                )
                break
            visited.add(cursor)
            cursor = trajectories[cursor]["trajectory"].get("parent_trajectory_id")
        parent_id = traj_obj.get("parent_trajectory_id")
        if isinstance(parent_id, str) and parent_id in trajectories:
            parent_action_id = traj_obj.get("parent_action_id")
            if (
                isinstance(parent_action_id, str)
                and parent_action_id not in trajectory_action_ids[parent_id]
            ):
                errors.append(
                    f"line {line_no}: unresolved-action-ref: parent_action_id '{parent_action_id}' not found in parent trajectory '{parent_id}'"
                )
            parent_step_id = traj_obj.get("parent_step_id")
            if is_json_int(parent_step_id) and parent_step_id not in trajectory_step_ids[parent_id]:
                errors.append(
                    f"line {line_no}: invalid-envelope-id: parent_step_id {parent_step_id} not found in parent trajectory '{parent_id}'"
                )


def validate_file(path, registry=None, single_session=False, warnings=None):
    content = Path(path).read_text(encoding="utf-8")
    return validate_trajectories_lines(
        content.splitlines(),
        registry=registry,
        single_session=single_session,
        warnings=warnings,
    )
