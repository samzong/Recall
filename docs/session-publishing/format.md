# Public Record Format

The public format is `recall-session-dataset` version 1. Each JSONL line is one
record derived from one export record with schema version 7. Field meanings
are inherited from the export record unless stated here; consumers must not
assume the public schema and the export schema share version numbers.

```json
{
  "schema": { "name": "recall-session-dataset", "version": 1 },
  "source_schema_version": 7,
  "session": {
    "id": "…", "source": "codex", "source_id": "…",
    "title": "…", "custom_title": null, "summary": null,
    "repo": { "remote": "github.com/samzong/Recall", "slug": "samzong/Recall", "name": "Recall" },
    "started_at": 1756684800000, "updated_at": 1756688400000,
    "message_count": 42, "entrypoint": "cli", "duration_minutes": 60,
    "topology": { "thread_role": "primary", "parents": [] }
  },
  "messages": [ { "seq": 1, "role": "user", "timestamp": 1756684800000, "content": "…" } ],
  "usage_events": [ { "…": "export usage event without source_path" } ],
  "events": [ { "…": "export event without source_path; files[] without cwd, target.absolute_path, target.repo_root" } ],
  "redaction": {
    "status": "redacted",
    "spans": 3,
    "entities": { "GITHUB_PAT": 1, "EMAIL_ADDRESS": 2 },
    "fields": [ "/messages/7/content", "/events/12/attrs_json/input/command" ]
  },
  "unavailable": []
}
```

Rules:

- `session.id`, `session.source`, and `session.source_id` are copied verbatim;
  `session.id` is the cross-collection identity. `session.repo` groups
  `repo_remote`, `repo_slug`, and `repo_name`, and is `null` when the export
  record has no repository identity.
- Local filesystem locations are removed, never redacted: `session.directory`,
  `session.source_file_path`, `usage_events[].source_path`,
  `events[].source_path`, `events[].files[].cwd`,
  `events[].files[].target.absolute_path`, and
  `events[].files[].target.repo_root`. `files[].path` and
  `target.repo_relative_path` are retained and scanned as text.
- Every other export field is retained, including `messages[].content`,
  `events[].attrs_json`, `usage_events[].raw_usage_json`, `parser_version`,
  `visibility`, `is_meta`, and `command_evidence_status`. Tool calls and
  results live in `events[]`; the extension does not reconstruct them into
  messages.
- `attrs_json` and `raw_usage_json` stay JSON strings. The adapter parses them,
  scans every string leaf, and re-serializes compactly; a string that fails to
  parse is scanned as one text value.
- Redacted spans are replaced in place by `[REDACTED:<ENTITY_TYPE>]`, where
  `ENTITY_TYPE` is the Gitleaks rule id in upper snake case or the Presidio
  entity name. Surrounding text is unchanged.
- `redaction.status` is `clean` or `redacted`. `redaction.fields` lists RFC 6901
  JSON Pointers to every field that changed; pointers into `attrs_json` and
  `raw_usage_json` continue through the parsed payload. Offsets and original
  values are never published.
- `unavailable` names top-level arrays the local index could not provide
  (`usage_events`, `events`), so an empty array means "none observed" and a
  listed name means "not available".
- Field additions are compatible changes. Removing, renaming, or changing the
  meaning of a published field bumps `schema.version`.

The manifest is `recall-session-dataset-manifest` version 1:

```json
{
  "schema": { "name": "recall-session-dataset-manifest", "version": 1 },
  "dataset_schema": { "name": "recall-session-dataset", "version": 1 },
  "publisher": { "author": "samzong" },
  "license": "CC-BY-4.0",
  "selection": {
    "project": { "kind": "slug", "value": "samzong/Recall" },
    "sources": [ "codex" ],
    "thread_roles": [ "primary", "subagent", "unknown" ],
    "time": { "field": "session.started_at", "since": "2026-08-01T00:00:00Z", "until": "2026-09-01T00:00:00Z", "timezone": "UTC" },
    "session_ids": { "include": [], "exclude": [] }
  },
  "files": [
    { "path": "project-samzong-recall_agent-codex_time-2026-08.recall.jsonl", "sha256": "…", "bytes": 1234567, "sessions": 57 }
  ],
  "redaction": {
    "sessions_redacted": 12,
    "entities": { "GITHUB_PAT": 3, "EMAIL_ADDRESS": 9 },
    "languages": [ "en", "zh" ],
    "tools": { "gitleaks": "8.30.1", "presidio-analyzer": "2.2.364", "presidio-anonymizer": "2.2.364", "spacy": "3.8.16" },
    "models": [ "en_core_web_lg-3.8.0", "zh_core_web_lg-3.8.0" ],
    "coverage_notes": [ "Chinese PII detection measured on synthetic fixtures only" ]
  },
  "producer": { "recall": "0.6.0", "recall-publish": "0.1.0", "protocol_version": 2, "source_schema_version": 7 },
  "prepared_at": "2026-09-18T03:49:00Z"
}
```

`license` is an SPDX identifier chosen by the publisher; `prepare` fails
without one. `files[].sha256` is the digest of the exact bytes uploaded.
