# First Delivery and Verification

The first delivery covers selection, local privacy processing, preview,
approval, upload, and a verified download link. Automatic ongoing publication,
readers, summaries, quality rankings, editorial workflows, and simultaneous
multi-platform delivery are outside this delivery.

Acceptance must demonstrate:

- Project, author, agent, time, and explicit session selection produce the
  intended set without rewriting session content.
- Redaction reaches metadata and nested tool payloads, preserves valid JSONL,
  and leaves unrelated content intact.
- Known secret and PII examples are detected; mixed-language false positives
  and misses are measured and exposed as coverage limitations.
- Scan failures and changes after approval cannot silently reach publication.
- Downloaded data matches the approved file digests; local originals remain
  unchanged.

Verification lives in the extension crate. Fixture export records under
`extensions/recall-publish/tests/fixtures/` contain synthetic secrets and
English and Chinese PII in messages, `attrs_json`, `raw_usage_json`, and
`files[].path`; a fake `recall` supplied through `RECALL_BIN` serves them.
Rust tests cover selection, field removal, pointer mapping, approval binding,
and digest verification. Scanner tests run through the real `uv` environment
and are skipped with a visible notice when `doctor` fails, so CI without the
environment cannot report false coverage. The first real upload targets a
throwaway private dataset owned by the publisher.

Publishers must choose the dataset's license and disclosure policy before a
real publication. This design does not establish scanner accuracy or a completed
implementation.
