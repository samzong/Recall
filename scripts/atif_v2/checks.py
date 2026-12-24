from atif_v2.schema_validator import is_json_int, parse_rfc3339_ns


INT32_MIN = -(1 << 31)
INT32_MAX = (1 << 31) - 1

RECALL_EXTENSION_KEY = "io.github.recall-org.recall"

CANONICAL_VARIANT_KEYS = frozenset({
    "multi",
    "subagent",
    "message_send",
    "message_read",
    "elicitation",
    "timer",
    "synthetic_context",
    "task_status",
    "task_list",
    "task_stop",
    "shell_command",
    "shell_send_input",
    "script_exec",
    "file_read",
    "file_write",
    "file_search",
    "file_list",
    "file_move",
    "file_delete",
    "search",
    "web_fetch",
    "skill_activate",
    "skill_reference",
    "skill_script",
    "generate_media",
    "extension",
    "resource_discovery",
})

MEDIA_PREFIX_BY_TYPE = {
    "image": "image/",
    "audio": "audio/",
    "video": "video/",
}


def check_step_metrics_inclusive(metrics, path, errors):
    if not isinstance(metrics, dict):
        return
    input_tokens = metrics.get("input_tokens")
    output_tokens = metrics.get("output_tokens")
    cache_read = metrics.get("cache_read_tokens")
    cache_write = metrics.get("cache_write_tokens")
    reasoning = metrics.get("reasoning_tokens")
    if cache_read is not None or cache_write is not None:
        if input_tokens is None:
            errors.append(f"{path}: non-inclusive-tokens: cache tokens require input_tokens")
        elif (
            is_json_int(input_tokens)
            and (cache_read is None or is_json_int(cache_read))
            and (cache_write is None or is_json_int(cache_write))
        ):
            cache_sum = (cache_read or 0) + (cache_write or 0)
            if input_tokens < cache_sum:
                errors.append(
                    f"{path}: non-inclusive-tokens: input_tokens ({input_tokens}) < cache_read_tokens + cache_write_tokens ({cache_sum})"
                )
    if reasoning is not None:
        if output_tokens is None:
            errors.append(f"{path}: non-inclusive-tokens: reasoning_tokens requires output_tokens")
        elif is_json_int(output_tokens) and is_json_int(reasoning) and output_tokens < reasoning:
            errors.append(
                f"{path}: non-inclusive-tokens: output_tokens ({output_tokens}) < reasoning_tokens ({reasoning})"
            )
    granular = metrics.get("granular")
    if isinstance(granular, list):
        for idx, item in enumerate(granular):
            check_step_metrics_inclusive(item, f"{path}.granular[{idx}]", errors)


def check_int32_field(obj, key, path, errors):
    if not isinstance(obj, dict) or key not in obj:
        return
    value = obj[key]
    if is_json_int(value) and not (INT32_MIN <= value <= INT32_MAX):
        errors.append(
            f"{path}.{key}: integer-out-of-range: value {value} outside signed int32 range"
        )


def check_final_metrics_inclusive(metrics, path, errors):
    if not isinstance(metrics, dict):
        return
    check_int32_field(metrics, "total_steps", path, errors)
    input_tokens = metrics.get("total_input_tokens")
    output_tokens = metrics.get("total_output_tokens")
    cache_read = metrics.get("total_cache_read_tokens")
    cache_write = metrics.get("total_cache_write_tokens")
    reasoning = metrics.get("total_reasoning_tokens")
    if cache_read is not None or cache_write is not None:
        if input_tokens is None:
            errors.append(
                f"{path}: non-inclusive-tokens: total cache tokens require total_input_tokens"
            )
        elif (
            is_json_int(input_tokens)
            and (cache_read is None or is_json_int(cache_read))
            and (cache_write is None or is_json_int(cache_write))
        ):
            cache_sum = (cache_read or 0) + (cache_write or 0)
            if input_tokens < cache_sum:
                errors.append(
                    f"{path}: non-inclusive-tokens: total_input_tokens ({input_tokens}) < total_cache_read_tokens + total_cache_write_tokens ({cache_sum})"
                )
    if reasoning is not None:
        if output_tokens is None:
            errors.append(
                f"{path}: non-inclusive-tokens: total_reasoning_tokens requires total_output_tokens"
            )
        elif is_json_int(output_tokens) and is_json_int(reasoning) and output_tokens < reasoning:
            errors.append(
                f"{path}: non-inclusive-tokens: total_output_tokens ({output_tokens}) < total_reasoning_tokens ({reasoning})"
            )
    granular = metrics.get("granular")
    if isinstance(granular, list):
        for idx, item in enumerate(granular):
            check_step_metrics_inclusive(item, f"{path}.granular[{idx}]", errors)


def check_time_order(obj, path, warnings):
    if not isinstance(obj, dict):
        return
    start_raw = obj.get("start_time")
    end_raw = obj.get("end_time")
    if isinstance(start_raw, str) and isinstance(end_raw, str):
        start_ns = parse_rfc3339_ns(start_raw)
        end_ns = parse_rfc3339_ns(end_raw)
        if start_ns is not None and end_ns is not None and start_ns > end_ns:
            warnings.append(
                f"{path}: chronology-inversion: start_time ({start_raw}) > end_time ({end_raw})"
            )


def check_recall_extension(extensions, scope, path, errors):
    if not isinstance(extensions, dict) or RECALL_EXTENSION_KEY not in extensions:
        return
    ext = extensions[RECALL_EXTENSION_KEY]
    ext_path = f"{path}.extensions[{RECALL_EXTENSION_KEY!r}]"
    if not isinstance(ext, dict):
        errors.append(f"{ext_path}: recall extension payload must be an object")
        return

    def expect_str(key):
        if key in ext and not isinstance(ext[key], str):
            errors.append(f"{ext_path}.{key}: expected string")

    def expect_bool(key):
        if key in ext and type(ext[key]) is not bool:
            errors.append(f"{ext_path}.{key}: expected boolean")

    def expect_nonneg_int(key):
        if key in ext and not (is_json_int(ext[key]) and ext[key] >= 0):
            errors.append(f"{ext_path}.{key}: expected non-negative integer")

    def expect_enum(key, allowed):
        if key in ext and (not isinstance(ext[key], str) or ext[key] not in allowed):
            errors.append(
                f"{ext_path}.{key}: expected one of {sorted(allowed)}, got {ext[key]!r}"
            )

    if scope == "meta":
        expect_str("exporter")
        expect_str("recall_version")
        expect_enum("fidelity", {"index", "native"})
    elif scope == "session":
        for key in (
            "session_id",
            "source",
            "source_id",
            "directory",
            "repo_remote",
            "repo_slug",
            "repo_name",
            "entrypoint",
            "custom_title",
            "summary",
            "source_file_path",
        ):
            expect_str(key)
        expect_nonneg_int("duration_minutes")
        expect_bool("local_only")
        expect_enum("thread_role", {"primary", "subagent"})
        if "parents" in ext:
            parents = ext["parents"]
            if not isinstance(parents, list):
                errors.append(f"{ext_path}.parents: expected array")
            else:
                for idx, parent in enumerate(parents):
                    if not isinstance(parent, dict):
                        errors.append(f"{ext_path}.parents[{idx}]: expected object")
                        continue
                    relation = parent.get("relation")
                    if not isinstance(relation, str) or relation not in {"spawn", "fork", "resume"}:
                        errors.append(f"{ext_path}.parents[{idx}].relation: invalid relation")
                    if not isinstance(parent.get("source"), str) or not parent["source"]:
                        errors.append(
                            f"{ext_path}.parents[{idx}].source: expected non-empty string"
                        )
                    if not isinstance(parent.get("source_id"), str) or not parent["source_id"]:
                        errors.append(
                            f"{ext_path}.parents[{idx}].source_id: expected non-empty string"
                        )
                    if "parent_action_id" in parent and not isinstance(
                        parent["parent_action_id"], str
                    ):
                        errors.append(
                            f"{ext_path}.parents[{idx}].parent_action_id: expected string"
                        )
    elif scope == "trajectory":
        for key in ("source", "source_id", "git_branch", "head_commit"):
            expect_str(key)
        expect_enum("thread_role", {"primary", "subagent"})
        if "schema_version" in ext and not (
            is_json_int(ext["schema_version"]) and ext["schema_version"] >= 1
        ):
            errors.append(f"{ext_path}.schema_version: expected integer >= 1")
        if "git_observations" in ext:
            if not isinstance(ext["git_observations"], list) or not all(
                isinstance(item, dict) for item in ext["git_observations"]
            ):
                errors.append(f"{ext_path}.git_observations: expected array of objects")
    elif scope == "step":
        expect_nonneg_int("message_seq")
        expect_nonneg_int("parser_version")
        expect_bool("is_meta")
        expect_str("raw_event_kind")
        expect_str("response_id")
        expect_enum("token_source", {"observed", "derived", "estimated"})
        expect_enum("visibility", {"visible", "hidden", "inactive"})
        if "event_seqs" in ext:
            if not isinstance(ext["event_seqs"], list) or not all(
                is_json_int(item) and item >= 0 for item in ext["event_seqs"]
            ):
                errors.append(f"{ext_path}.event_seqs: expected array of non-negative integers")
        if "usage_event_keys" in ext:
            if not isinstance(ext["usage_event_keys"], list) or not all(
                isinstance(item, str) for item in ext["usage_event_keys"]
            ):
                errors.append(f"{ext_path}.usage_event_keys: expected array of strings")
    elif scope == "action":
        expect_nonneg_int("event_seq")
        for key in ("kind", "status", "target", "source_event_id", "tool_call_id"):
            expect_str(key)
        expect_enum("command_evidence_status", {"complete", "unsupported", "limit_exceeded"})
        if "files" in ext:
            if not isinstance(ext["files"], list) or not all(
                isinstance(item, dict) for item in ext["files"]
            ):
                errors.append(f"{ext_path}.files: expected array of objects")


def check_canonical_recursive(canonical, path, errors):
    if not isinstance(canonical, dict):
        return
    present_variants = [key for key in CANONICAL_VARIANT_KEYS if key in canonical]
    canonical_type = canonical.get("type")
    if canonical_type == "mcp_tool":
        if present_variants:
            errors.append(
                f"{path}: invalid-canonical-action: mcp_tool must not carry variant keys {present_variants}"
            )
    elif len(present_variants) > 1:
        errors.append(
            f"{path}: invalid-canonical-action: multiple canonical variants present: {sorted(present_variants)}"
        )
    subagent = canonical.get("subagent")
    if isinstance(subagent, dict) and "usage" in subagent:
        check_final_metrics_inclusive(subagent["usage"], f"{path}.subagent.usage", errors)
    shell_command = canonical.get("shell_command")
    if isinstance(shell_command, dict):
        check_int32_field(shell_command, "exit_code", f"{path}.shell_command", errors)
    script_exec = canonical.get("script_exec")
    if isinstance(script_exec, dict):
        check_int32_field(script_exec, "exit_code", f"{path}.script_exec", errors)
    multi = canonical.get("multi")
    if isinstance(multi, dict) and isinstance(multi.get("actions"), list):
        for idx, child in enumerate(multi["actions"]):
            check_canonical_recursive(child, f"{path}.multi.actions[{idx}]", errors)


def check_content_parts(parts, action_ids, path, errors):
    if not isinstance(parts, list):
        return
    for idx, part in enumerate(parts):
        if not isinstance(part, dict):
            continue
        part_path = f"{path}[{idx}]"
        part_type = part.get("type")
        if part_type == "action":
            ref_id = part.get("action_id")
            if not isinstance(ref_id, str) or ref_id not in action_ids:
                errors.append(
                    f"{part_path}: unresolved-action-ref: action_id '{ref_id}' not in step.actions"
                )
        elif isinstance(part_type, str) and part_type in MEDIA_PREFIX_BY_TYPE:
            source = part.get("source")
            if isinstance(source, dict):
                media_type = source.get("media_type")
                prefix = MEDIA_PREFIX_BY_TYPE[part_type]
                if isinstance(media_type, str) and not media_type.startswith(prefix):
                    errors.append(
                        f"{part_path}: invalid-content-part: media_type '{media_type}' does not match '{part_type}'"
                    )
        check_recall_extension(part.get("extensions"), "content", part_path, errors)


def check_environments(environments, path, errors):
    if not isinstance(environments, list) or len(environments) <= 1:
        return
    seen_names = set()
    for idx, env in enumerate(environments):
        if not isinstance(env, dict):
            continue
        name = env.get("name")
        if not isinstance(name, str) or not name:
            errors.append(
                f"{path}[{idx}]: invalid-environment-name: name required when multiple environments exist"
            )
        elif name in seen_names:
            errors.append(f"{path}[{idx}]: invalid-environment-name: duplicate environment name '{name}'")
        else:
            seen_names.add(name)
