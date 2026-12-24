#!/usr/bin/env python3
import argparse
import copy
import json
from pathlib import Path
import sys

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parent))

from atif_v2.schema_validator import EXAMPLE_FILE, SchemaRegistry
from atif_v2.semantics import (
    RECALL_EXTENSION_KEY,
    validate_file,
    validate_trajectories_lines,
)


def mutate_records(records):
    return [json.dumps(record, separators=(",", ":")) for record in records]


def run_self_test():
    registry = SchemaRegistry.load()
    example_lines = EXAMPLE_FILE.read_text(encoding="utf-8").splitlines()
    baseline_errors = validate_trajectories_lines(
        example_lines, registry=registry, single_session=True
    )
    assert not baseline_errors, f"pinned upstream example failed validation: {baseline_errors}"

    base_records = [json.loads(line) for line in example_lines]
    cases = []

    bad_cache = copy.deepcopy(base_records)
    bad_cache[4]["step"]["metrics"]["input_tokens"] = 999
    bad_cache[4]["step"]["metrics"]["cache_read_tokens"] = 1000
    cases.append(("input_tokens < cache_read_tokens", bad_cache, "non-inclusive-tokens"))

    bad_reasoning = copy.deepcopy(base_records)
    bad_reasoning[4]["step"]["metrics"]["output_tokens"] = 10
    bad_reasoning[4]["step"]["metrics"]["reasoning_tokens"] = 11
    cases.append(("output_tokens < reasoning_tokens", bad_reasoning, "non-inclusive-tokens"))

    missing_input_for_cache = copy.deepcopy(base_records)
    del missing_input_for_cache[4]["step"]["metrics"]["input_tokens"]
    cases.append(
        ("cache_read_tokens without input_tokens", missing_input_for_cache, "requires 'input_tokens'")
    )

    skipped_step = copy.deepcopy(base_records)
    skipped_step[4]["step"]["step_id"] = 3
    skipped_step[5]["step"]["step_id"] = 4
    cases.append(("skipped step_id 1 -> 3", skipped_step, "non-contiguous-step-id"))

    missing_meta = copy.deepcopy(base_records[1:])
    cases.append(("missing line-1 meta header", missing_meta, "invalid-meta-header"))

    wrong_doc_type = copy.deepcopy(base_records)
    wrong_doc_type[0]["meta"]["document_type"] = "events"
    cases.append(("document_type != trajectories", wrong_doc_type, "invalid-record-type"))

    unknown_field = copy.deepcopy(base_records)
    unknown_field[3]["step"]["unexpected_field"] = True
    cases.append(
        ("unknown extra field rejected by schema", unknown_field, "unexpected property 'unexpected_field'")
    )

    broken_canonical = copy.deepcopy(base_records)
    del broken_canonical[4]["step"]["actions"][0]["canonical"]["shell_command"]["command"]
    cases.append(
        ("broken CanonicalAction missing required field", broken_canonical, "missing required property 'command'")
    )

    bad_chronology = copy.deepcopy(base_records)
    bad_chronology[5]["step"]["start_time"] = "2026-10-30T18:00:00Z"
    chronology_warnings = []
    chronology_errs = validate_trajectories_lines(
        mutate_records(bad_chronology), registry=registry, warnings=chronology_warnings
    )
    assert not chronology_errs, f"chronology-inversion must be non-fatal warning: {chronology_errs}"
    assert any("chronology-inversion" in warn for warn in chronology_warnings), (
        f"chronology-inversion warning not emitted: {chronology_warnings}"
    )

    bad_root_lineage = copy.deepcopy(base_records)
    bad_root_lineage[2]["trajectory"]["trajectory_depth"] = 1
    cases.append(
        ("root trajectory with non-zero depth", bad_root_lineage, "recall-root-contradictory-lineage")
    )

    bad_root_ancestors = copy.deepcopy(base_records)
    bad_root_ancestors[2]["trajectory"]["ancestor_trajectory_ids"] = ["ghost"]
    cases.append(
        ("root trajectory with ancestors", bad_root_ancestors, "recall-root-contradictory-lineage")
    )

    bad_int32_exit = copy.deepcopy(base_records)
    bad_int32_exit[4]["step"]["actions"][0]["canonical"]["shell_command"]["exit_code"] = 2_147_483_648
    cases.append(("exit_code exceeding signed int32", bad_int32_exit, "integer-out-of-range"))

    bad_unhashable_part = copy.deepcopy(base_records)
    bad_unhashable_part[3]["step"]["content"][0]["type"] = ["text"]
    cases.append(("unhashable content part type", bad_unhashable_part, "expected type"))

    empty_trajectories = [
        {"type": "meta", "meta": {"schema_version": "ATIF-v2.0", "document_type": "trajectories"}}
    ]
    empty_errs = validate_trajectories_lines(mutate_records(empty_trajectories), registry=registry)
    assert not empty_errs, f"header-only empty trajectories document should pass: {empty_errs}"
    empty_single_errs = validate_trajectories_lines(
        mutate_records(empty_trajectories), registry=registry, single_session=True
    )
    assert empty_single_errs, "single_session=True must reject empty trajectories document"

    standalone_traj = copy.deepcopy(base_records[2])
    del standalone_traj["session_id"]
    standalone_traj["trajectory"]["step_count"] = 0
    del standalone_traj["trajectory"]["first_step_id"]
    standalone_doc = [empty_trajectories[0], standalone_traj]
    standalone_errs = validate_trajectories_lines(mutate_records(standalone_doc), registry=registry)
    assert not standalone_errs, f"standalone trajectory without session should pass: {standalone_errs}"

    bad_recall_ext = copy.deepcopy(base_records)
    bad_recall_ext[1]["session"]["extensions"] = {
        RECALL_EXTENSION_KEY: {"duration_minutes": "not-an-int"}
    }
    cases.append(("invalid Recall extension field type", bad_recall_ext, "expected non-negative integer"))

    bad_final_metrics = copy.deepcopy(base_records)
    bad_final_metrics[1]["session"]["final_metrics"]["total_cache_write_tokens"] = 500
    cases.append(
        (
            "FinalMetrics total_input_tokens < cache_read + cache_write",
            bad_final_metrics,
            "non-inclusive-tokens",
        )
    )

    bad_multi_variant = copy.deepcopy(base_records)
    bad_multi_variant[4]["step"]["actions"][0]["canonical"]["file_read"] = {"path": "a.py"}
    cases.append(
        (
            "CanonicalAction multiple variant exclusivity",
            bad_multi_variant,
            "invalid-canonical-action",
        )
    )

    bad_trailing_newline = copy.deepcopy(base_records)
    bad_trailing_newline[0]["meta"]["create_time"] = "2026-10-30T18:00:07Z\n"
    cases.append(("RFC 3339 timestamp with trailing newline", bad_trailing_newline, "invalid RFC 3339 timestamp"))

    bad_malformed_types = copy.deepcopy(base_records)
    bad_malformed_types[0]["meta"]["manifest"]["sessions"] = None
    bad_malformed_types[4]["step"]["metrics"]["input_tokens"] = "1200"
    cases.append(("malformed field types return structured errors", bad_malformed_types, "expected type"))

    delta_no_first_step = copy.deepcopy(base_records)
    del delta_no_first_step[6]["trajectory"]["first_step_id"]
    delta_errs = validate_trajectories_lines(mutate_records(delta_no_first_step), registry=registry)
    assert not delta_errs, f"delta mode without optional first_step_id should pass: {delta_errs}"

    for label, records, expected_fragment in cases:
        errs = validate_trajectories_lines(mutate_records(records), registry=registry)
        assert errs, f"negative case '{label}' unexpectedly passed"
        assert any(expected_fragment in err for err in errs), (
            f"negative case '{label}' did not emit '{expected_fragment}': {errs}"
        )


def check_atif_v2():
    run_self_test()


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--self-test", action="store_true")
    parser.add_argument("--single-session", action="store_true")
    parser.add_argument("files", nargs="*", type=Path)
    args = parser.parse_args()

    if not args.self_test and not args.files:
        parser.error("pass --self-test or at least one .atif.jsonl file")

    try:
        registry = SchemaRegistry.load()
        if args.self_test:
            run_self_test()
            print(
                "PASS: ATIF v2.0 provenance, schema coverage, upstream example, warning checks, and fault-injection checks"
            )
        failed = False
        for file_path in args.files:
            warnings = []
            if str(file_path) == "-":
                errors = validate_trajectories_lines(
                    sys.stdin.read().splitlines(),
                    registry=registry,
                    single_session=args.single_session,
                    warnings=warnings,
                )
            else:
                errors = validate_file(
                    file_path,
                    registry=registry,
                    single_session=args.single_session,
                    warnings=warnings,
                )
            for warn in warnings:
                print(f"WARN: {file_path}: {warn}", file=sys.stderr)
            if errors:
                failed = True
                print(f"FAIL: {file_path}", file=sys.stderr)
                for err in errors:
                    print(f"  - {err}", file=sys.stderr)
            else:
                print(f"PASS: {file_path}")
        if failed:
            sys.exit(1)
    except Exception as exc:
        print(f"ERROR: {exc}", file=sys.stderr)
        sys.exit(1)


if __name__ == "__main__":
    main()
