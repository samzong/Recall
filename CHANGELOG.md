# Changelog


## [1.3.0](https://github.com/recall-org/Recall/compare/v1.2.0...v1.3.0) (2026-12-24)


[Back up your index](https://github.com/recall-org/Recall/blob/v1.3.0/README.md#back-up-and-restore-the-index) before you run Recall 1.3.0. Recall 1.2.0 and 1.3.0-rc.1 cannot open the upgraded index.
To return to an earlier version, restore the backup. Changes after the backup stay in the newer index.

### Features

* **website:** publish the Recall blog and linked command guides ([#565](https://github.com/recall-org/Recall/pull/565))
* **tui:** show agent icons in the usage dashboard ([#569](https://github.com/recall-org/Recall/pull/569))
* **website:** showcase Recall in a terminal interface ([#570](https://github.com/recall-org/Recall/pull/570))
* **tui:** show agent icons in handoff and selection popups ([#573](https://github.com/recall-org/Recall/pull/573))
* **scope:** support multi-repo project groups in search, TUI, MCP and usage ([#619](https://github.com/recall-org/Recall/pull/619))
* **mcp:** trim default responses before budget fit and reject unknown fields ([#622](https://github.com/recall-org/Recall/pull/622))
* **search:** add message filters, covering indexes, and inline context ([#623](https://github.com/recall-org/Recall/pull/623))
* **search:** add message aggregation and cli file-history parity ([#624](https://github.com/recall-org/Recall/pull/624))
* **search:** add bounded regex matching across cli and mcp ([#625](https://github.com/recall-org/Recall/pull/625))
* **cli:** speed up local make install and report build commit in info ([#632](https://github.com/recall-org/Recall/pull/632))
* **search:** add tool-call failure search and harden CLI search modes ([#633](https://github.com/recall-org/Recall/pull/633))
* **adapters:** add stepcode session adapter ([#636](https://github.com/recall-org/Recall/pull/636))
* **adapters:** add Hermes Agent sessions ([#638](https://github.com/recall-org/Recall/pull/638))
* **export:** add redact-secrets and strip-host-paths to session export ([#646](https://github.com/recall-org/Recall/pull/646))
* **atif:** add ATIF v2.0 schema gate and shared types ([#651](https://github.com/recall-org/Recall/pull/651))
* **import:** support ATIF v2.0 consolidated trajectories ([#653](https://github.com/recall-org/Recall/pull/653))
* **export:** add opt-in ATIF v2.0 trajectory export ([#652](https://github.com/recall-org/Recall/pull/652))
* **db:** add lossless v44 ATIF semantic metadata columns ([#654](https://github.com/recall-org/Recall/pull/654))
* **adapters:** populate Claude Code lineage and compaction metadata ([#655](https://github.com/recall-org/Recall/pull/655))
* **codex:** capture ATIF v2.0 lineage and turn metadata ([#656](https://github.com/recall-org/Recall/pull/656))
* **adapters:** populate Claude Code event status and truncation ([#658](https://github.com/recall-org/Recall/pull/658))
* **adapters:** add shared ATIF metadata helpers and Gemini v44 semantics ([#657](https://github.com/recall-org/Recall/pull/657))
* **codex:** capture ATIF v2.0 compaction and truncation metadata ([#659](https://github.com/recall-org/Recall/pull/659))
* **share:** show share IDs and add interactive unpublish picker ([#660](https://github.com/recall-org/Recall/pull/660))
* **adapters:** populate Cursor composer ATIF v2.0 v44 metadata ([#661](https://github.com/recall-org/Recall/pull/661))
* **adapters:** populate OpenCode legacy ATIF v2.0 v44 semantics ([#662](https://github.com/recall-org/Recall/pull/662))
* **adapters:** populate Goose ATIF v2.0 v44 semantic metadata ([#663](https://github.com/recall-org/Recall/pull/663))
* **codex:** capture ATIF v2.0 tool exit codes, timing, and errors ([#664](https://github.com/recall-org/Recall/pull/664))
* **adapters:** populate OpenCode v2 SQLite ATIF v2.0 v44 semantics ([#666](https://github.com/recall-org/Recall/pull/666))
* **adapters:** populate Cursor transcript ATIF v2.0 v44 metadata ([#665](https://github.com/recall-org/Recall/pull/665))


### Fixes

* **pages:** reuse the build artifact when retrying a deployment ([#561](https://github.com/recall-org/Recall/pull/561))
* **session:** isolate restored aliases and refresh usage ownership ([#581](https://github.com/recall-org/Recall/pull/581))
* **sync:** check database values and restore failed unit updates ([#592](https://github.com/recall-org/Recall/pull/592))
* **release:** require archive execution and inspect glibc versions ([#600](https://github.com/recall-org/Recall/pull/600))
* **sync:** release unscheduled FSEvents streams without invalidation ([#609](https://github.com/recall-org/Recall/pull/609))
* **ci:** use Node 24 actions for artifacts and Pages ([#615](https://github.com/recall-org/Recall/pull/615))
* **scope:** harden project group defaults, local_root fallback, validation and docs ([#620](https://github.com/recall-org/Recall/pull/620))
* **sync:** stabilize WAL snapshots and clear progress before notices ([#635](https://github.com/recall-org/Recall/pull/635))
* **search:** fix tool-call filtering, truncation, and JSON excerpts ([#640](https://github.com/recall-org/Recall/pull/640))
* **search:** preserve head and tail in error excerpts and results ([#641](https://github.com/recall-org/Recall/pull/641))
* **usage:** invalidate stale reports and simplify audited paths ([#642](https://github.com/recall-org/Recall/pull/642))
* **ci:** use build-mode none for Rust CodeQL extractor ([#669](https://github.com/recall-org/Recall/pull/669))
* **ci:** unblock merge_group pull-request check and run linux in merge queue ([#671](https://github.com/recall-org/Recall/pull/671))


### Performance

* **tui:** speed up startup, search and conversation loading ([#575](https://github.com/recall-org/Recall/pull/575))
* **sync:** speed up incremental and single-session indexing ([#614](https://github.com/recall-org/Recall/pull/614))
* **ci:** cache builds, parallelize clippy, and add merge queue support ([#667](https://github.com/recall-org/Recall/pull/667))
* **ci:** move macOS and Windows CI to nightly and release gates ([#670](https://github.com/recall-org/Recall/pull/670))


### Refactors

* remove unreachable Rust branches and unused website code ([#574](https://github.com/recall-org/Recall/pull/574))
* **core:** remove duplicate adapter, search and TUI code ([#576](https://github.com/recall-org/Recall/pull/576))
* **adapters:** unify scan dispatch and remove unused full scans ([#577](https://github.com/recall-org/Recall/pull/577))
* **sync:** simplify session writes, restore and remote transfers ([#579](https://github.com/recall-org/Recall/pull/579))
* **events:** simplify file history and evidence paging ([#582](https://github.com/recall-org/Recall/pull/582))
* **adapters:** share usage and tool event parsing across session formats ([#583](https://github.com/recall-org/Recall/pull/583))
* **db:** share usage ownership and rollup calculations ([#584](https://github.com/recall-org/Recall/pull/584))
* **adapters:** check numeric bounds and simplify session parsing ([#593](https://github.com/recall-org/Recall/pull/593))
* **adapters:** check session data and isolate Gemini home tests ([#594](https://github.com/recall-org/Recall/pull/594))
* **core:** check numeric bounds and replace share files atomically ([#599](https://github.com/recall-org/Recall/pull/599))
* **core:** replace chrono with jiff and upgrade rmcp ([#603](https://github.com/recall-org/Recall/pull/603))
* **cli:** drop --failed shorthand in favor of --calls --status error ([#634](https://github.com/recall-org/Recall/pull/634))


### Documentation

* **website:** add the Recall Intelligence blog post ([#568](https://github.com/recall-org/Recall/pull/568))
* **ci:** document required checks on the default branch ([#612](https://github.com/recall-org/Recall/pull/612))
* **mcp:** list the tools that accept invocation_nonce ([#630](https://github.com/recall-org/Recall/pull/630))
* **governance:** add repository governance and community files ([#649](https://github.com/recall-org/Recall/pull/649))


## [1.3.0-rc.2](https://github.com/recall-org/Recall/compare/v1.2.0...v1.3.0-rc.2) (2026-12-24)


[Back up your index](https://github.com/recall-org/Recall/blob/v1.3.0-rc.2/README.md#back-up-and-restore-the-index) before you run this candidate. Recall 1.2.0 and 1.3.0-rc.1 cannot open the upgraded index.
To return to an earlier version, restore the backup. Changes after the backup stay in the newer index.

### Features

* **website:** publish the Recall blog and linked command guides ([#565](https://github.com/recall-org/Recall/pull/565))
* **tui:** show agent icons in the usage dashboard ([#569](https://github.com/recall-org/Recall/pull/569))
* **website:** showcase Recall in a terminal interface ([#570](https://github.com/recall-org/Recall/pull/570))
* **tui:** show agent icons in handoff and selection popups ([#573](https://github.com/recall-org/Recall/pull/573))
* **scope:** support multi-repo project groups in search, TUI, MCP and usage ([#619](https://github.com/recall-org/Recall/pull/619))
* **mcp:** trim default responses before budget fit and reject unknown fields ([#622](https://github.com/recall-org/Recall/pull/622))
* **search:** add message filters, covering indexes, and inline context ([#623](https://github.com/recall-org/Recall/pull/623))
* **search:** add message aggregation and cli file-history parity ([#624](https://github.com/recall-org/Recall/pull/624))
* **search:** add bounded regex matching across cli and mcp ([#625](https://github.com/recall-org/Recall/pull/625))
* **cli:** speed up local make install and report build commit in info ([#632](https://github.com/recall-org/Recall/pull/632))
* **search:** add tool-call failure search and harden CLI search modes ([#633](https://github.com/recall-org/Recall/pull/633))
* **adapters:** add stepcode session adapter ([#636](https://github.com/recall-org/Recall/pull/636))
* **adapters:** add Hermes Agent sessions ([#638](https://github.com/recall-org/Recall/pull/638))
* **export:** add redact-secrets and strip-host-paths to session export ([#646](https://github.com/recall-org/Recall/pull/646))
* **atif:** add ATIF v2.0 schema gate and shared types ([#651](https://github.com/recall-org/Recall/pull/651))
* **import:** support ATIF v2.0 consolidated trajectories ([#653](https://github.com/recall-org/Recall/pull/653))
* **export:** add opt-in ATIF v2.0 trajectory export ([#652](https://github.com/recall-org/Recall/pull/652))
* **db:** add lossless v44 ATIF semantic metadata columns ([#654](https://github.com/recall-org/Recall/pull/654))
* **adapters:** populate Claude Code lineage and compaction metadata ([#655](https://github.com/recall-org/Recall/pull/655))
* **codex:** capture ATIF v2.0 lineage and turn metadata ([#656](https://github.com/recall-org/Recall/pull/656))
* **adapters:** populate Claude Code event status and truncation ([#658](https://github.com/recall-org/Recall/pull/658))
* **adapters:** add shared ATIF metadata helpers and Gemini v44 semantics ([#657](https://github.com/recall-org/Recall/pull/657))
* **codex:** capture ATIF v2.0 compaction and truncation metadata ([#659](https://github.com/recall-org/Recall/pull/659))
* **share:** show share IDs and add interactive unpublish picker ([#660](https://github.com/recall-org/Recall/pull/660))
* **adapters:** populate Cursor composer ATIF v2.0 v44 metadata ([#661](https://github.com/recall-org/Recall/pull/661))
* **adapters:** populate OpenCode legacy ATIF v2.0 v44 semantics ([#662](https://github.com/recall-org/Recall/pull/662))
* **adapters:** populate Goose ATIF v2.0 v44 semantic metadata ([#663](https://github.com/recall-org/Recall/pull/663))
* **codex:** capture ATIF v2.0 tool exit codes, timing, and errors ([#664](https://github.com/recall-org/Recall/pull/664))
* **adapters:** populate OpenCode v2 SQLite ATIF v2.0 v44 semantics ([#666](https://github.com/recall-org/Recall/pull/666))
* **adapters:** populate Cursor transcript ATIF v2.0 v44 metadata ([#665](https://github.com/recall-org/Recall/pull/665))


### Fixes

* **pages:** reuse the build artifact when retrying a deployment ([#561](https://github.com/recall-org/Recall/pull/561))
* **session:** isolate restored aliases and refresh usage ownership ([#581](https://github.com/recall-org/Recall/pull/581))
* **sync:** check database values and restore failed unit updates ([#592](https://github.com/recall-org/Recall/pull/592))
* **release:** require archive execution and inspect glibc versions ([#600](https://github.com/recall-org/Recall/pull/600))
* **sync:** release unscheduled FSEvents streams without invalidation ([#609](https://github.com/recall-org/Recall/pull/609))
* **ci:** use Node 24 actions for artifacts and Pages ([#615](https://github.com/recall-org/Recall/pull/615))
* **scope:** harden project group defaults, local_root fallback, validation and docs ([#620](https://github.com/recall-org/Recall/pull/620))
* **sync:** stabilize WAL snapshots and clear progress before notices ([#635](https://github.com/recall-org/Recall/pull/635))
* **search:** fix tool-call filtering, truncation, and JSON excerpts ([#640](https://github.com/recall-org/Recall/pull/640))
* **search:** preserve head and tail in error excerpts and results ([#641](https://github.com/recall-org/Recall/pull/641))
* **usage:** invalidate stale reports and simplify audited paths ([#642](https://github.com/recall-org/Recall/pull/642))
* **ci:** use build-mode none for Rust CodeQL extractor ([#669](https://github.com/recall-org/Recall/pull/669))
* **ci:** unblock merge_group pull-request check and run linux in merge queue ([#671](https://github.com/recall-org/Recall/pull/671))


### Performance

* **tui:** speed up startup, search and conversation loading ([#575](https://github.com/recall-org/Recall/pull/575))
* **sync:** speed up incremental and single-session indexing ([#614](https://github.com/recall-org/Recall/pull/614))
* **ci:** cache builds, parallelize clippy, and add merge queue support ([#667](https://github.com/recall-org/Recall/pull/667))
* **ci:** move macOS and Windows CI to nightly and release gates ([#670](https://github.com/recall-org/Recall/pull/670))


### Refactors

* remove unreachable Rust branches and unused website code ([#574](https://github.com/recall-org/Recall/pull/574))
* **core:** remove duplicate adapter, search and TUI code ([#576](https://github.com/recall-org/Recall/pull/576))
* **adapters:** unify scan dispatch and remove unused full scans ([#577](https://github.com/recall-org/Recall/pull/577))
* **sync:** simplify session writes, restore and remote transfers ([#579](https://github.com/recall-org/Recall/pull/579))
* **events:** simplify file history and evidence paging ([#582](https://github.com/recall-org/Recall/pull/582))
* **adapters:** share usage and tool event parsing across session formats ([#583](https://github.com/recall-org/Recall/pull/583))
* **db:** share usage ownership and rollup calculations ([#584](https://github.com/recall-org/Recall/pull/584))
* **adapters:** check numeric bounds and simplify session parsing ([#593](https://github.com/recall-org/Recall/pull/593))
* **adapters:** check session data and isolate Gemini home tests ([#594](https://github.com/recall-org/Recall/pull/594))
* **core:** check numeric bounds and replace share files atomically ([#599](https://github.com/recall-org/Recall/pull/599))
* **core:** replace chrono with jiff and upgrade rmcp ([#603](https://github.com/recall-org/Recall/pull/603))
* **cli:** drop --failed shorthand in favor of --calls --status error ([#634](https://github.com/recall-org/Recall/pull/634))


### Documentation

* **website:** add the Recall Intelligence blog post ([#568](https://github.com/recall-org/Recall/pull/568))
* **ci:** document required checks on the default branch ([#612](https://github.com/recall-org/Recall/pull/612))
* **mcp:** list the tools that accept invocation_nonce ([#630](https://github.com/recall-org/Recall/pull/630))
* **governance:** add repository governance and community files ([#649](https://github.com/recall-org/Recall/pull/649))


## [1.3.0-rc.1](https://github.com/samzong/Recall/compare/v1.2.0...v1.3.0-rc.1) (2026-12-22)


[Back up your index](https://github.com/samzong/Recall/blob/v1.3.0-rc.1/README.md#back-up-and-restore-the-index) before you run this candidate. Recall 1.2.0 cannot open the upgraded index.
To return to 1.2.0, restore the backup. Changes after the backup stay in the newer index.

### Features

* **website:** publish the Recall blog and linked command guides ([#565](https://github.com/samzong/Recall/issues/565))
* **tui:** show agent icons in the usage dashboard ([#569](https://github.com/samzong/Recall/issues/569))
* **website:** showcase Recall in a terminal interface ([#570](https://github.com/samzong/Recall/issues/570))
* **tui:** show agent icons in handoff and selection popups ([#573](https://github.com/samzong/Recall/issues/573))
* **scope:** support multi-repo project groups in search, TUI, MCP and usage ([#619](https://github.com/samzong/Recall/issues/619))
* **mcp:** trim default responses before budget fit and reject unknown fields ([#622](https://github.com/samzong/Recall/issues/622))
* **search:** add message filters, covering indexes, and inline context ([#623](https://github.com/samzong/Recall/issues/623))
* **search:** add message aggregation and cli file-history parity ([#624](https://github.com/samzong/Recall/issues/624))
* **search:** add bounded regex matching across cli and mcp ([#625](https://github.com/samzong/Recall/issues/625))


### Fixes

* **pages:** reuse the build artifact when retrying a deployment ([#561](https://github.com/samzong/Recall/issues/561))
* **session:** isolate restored aliases and refresh usage ownership ([#581](https://github.com/samzong/Recall/issues/581))
* **sync:** check database values and restore failed unit updates ([#592](https://github.com/samzong/Recall/issues/592))
* **release:** require archive execution and inspect glibc versions ([#600](https://github.com/samzong/Recall/issues/600))
* **sync:** release unscheduled FSEvents streams without invalidation ([#609](https://github.com/samzong/Recall/issues/609))
* **ci:** use Node 24 actions for artifacts and Pages ([#615](https://github.com/samzong/Recall/issues/615))
* **scope:** harden project group defaults, local_root fallback, validation and docs ([#620](https://github.com/samzong/Recall/issues/620))


### Performance

* **tui:** speed up startup, search and conversation loading ([#575](https://github.com/samzong/Recall/issues/575))
* **sync:** speed up incremental and single-session indexing ([#614](https://github.com/samzong/Recall/issues/614))


### Refactors

* remove unreachable Rust branches and unused website code ([#574](https://github.com/samzong/Recall/issues/574))
* **core:** remove duplicate adapter, search and TUI code ([#576](https://github.com/samzong/Recall/issues/576))
* **adapters:** unify scan dispatch and remove unused full scans ([#577](https://github.com/samzong/Recall/issues/577))
* **sync:** simplify session writes, restore and remote transfers ([#579](https://github.com/samzong/Recall/issues/579))
* **events:** simplify file history and evidence paging ([#582](https://github.com/samzong/Recall/issues/582))
* **adapters:** share usage and tool event parsing across session formats ([#583](https://github.com/samzong/Recall/issues/583))
* **db:** share usage ownership and rollup calculations ([#584](https://github.com/samzong/Recall/issues/584))
* **adapters:** check numeric bounds and simplify session parsing ([#593](https://github.com/samzong/Recall/issues/593))
* **adapters:** check session data and isolate Gemini home tests ([#594](https://github.com/samzong/Recall/issues/594))
* **core:** check numeric bounds and replace share files atomically ([#599](https://github.com/samzong/Recall/issues/599))
* **core:** replace chrono with jiff and upgrade rmcp ([#603](https://github.com/samzong/Recall/issues/603))


### Documentation

* **website:** add the Recall Intelligence blog post ([#568](https://github.com/samzong/Recall/issues/568))
* **ci:** document required checks on the default branch ([#612](https://github.com/samzong/Recall/issues/612))


## [1.2.1-rc.1](https://github.com/samzong/Recall/compare/v1.2.0...v1.2.1-rc.1) (2026-12-21)


[Back up your index](https://github.com/samzong/Recall/blob/v1.2.1-rc.1/README.md#back-up-and-restore-the-index) before you run this candidate. Recall 1.2.0 cannot open the upgraded index.
To return to 1.2.0, restore the backup. Changes after the backup stay in the newer index.

### Features

* **website:** publish the Recall blog and linked command guides ([#565](https://github.com/samzong/Recall/issues/565))
* **tui:** show agent icons in the usage dashboard ([#569](https://github.com/samzong/Recall/issues/569))
* **website:** showcase Recall in a terminal interface ([#570](https://github.com/samzong/Recall/issues/570))
* **tui:** show agent icons in handoff and selection popups ([#573](https://github.com/samzong/Recall/issues/573))


### Fixes

* **pages:** reuse the build artifact when retrying a deployment ([#561](https://github.com/samzong/Recall/issues/561))
* **session:** isolate restored aliases and refresh usage ownership ([#581](https://github.com/samzong/Recall/issues/581))
* **sync:** check database values and restore failed unit updates ([#592](https://github.com/samzong/Recall/issues/592))
* **release:** require archive execution and inspect glibc versions ([#600](https://github.com/samzong/Recall/issues/600))
* **sync:** release unscheduled FSEvents streams without invalidation ([#609](https://github.com/samzong/Recall/issues/609))
* **ci:** use Node 24 actions for artifacts and Pages ([#615](https://github.com/samzong/Recall/issues/615))


### Performance

* **tui:** speed up startup, search and conversation loading ([#575](https://github.com/samzong/Recall/issues/575))
* **sync:** speed up incremental and single-session indexing ([#614](https://github.com/samzong/Recall/issues/614))


### Refactors

* remove unreachable Rust branches and unused website code ([#574](https://github.com/samzong/Recall/issues/574))
* **core:** remove duplicate adapter, search and TUI code ([#576](https://github.com/samzong/Recall/issues/576))
* **adapters:** unify scan dispatch and remove unused full scans ([#577](https://github.com/samzong/Recall/issues/577))
* **sync:** simplify session writes, restore and remote transfers ([#579](https://github.com/samzong/Recall/issues/579))
* **events:** simplify file history and evidence paging ([#582](https://github.com/samzong/Recall/issues/582))
* **adapters:** share usage and tool event parsing across session formats ([#583](https://github.com/samzong/Recall/issues/583))
* **db:** share usage ownership and rollup calculations ([#584](https://github.com/samzong/Recall/issues/584))
* **adapters:** check numeric bounds and simplify session parsing ([#593](https://github.com/samzong/Recall/issues/593))
* **adapters:** check session data and isolate Gemini home tests ([#594](https://github.com/samzong/Recall/issues/594))
* **core:** check numeric bounds and replace share files atomically ([#599](https://github.com/samzong/Recall/issues/599))
* **core:** replace chrono with jiff and upgrade rmcp ([#603](https://github.com/samzong/Recall/issues/603))


### Documentation

* **website:** add the Recall Intelligence blog post ([#568](https://github.com/samzong/Recall/issues/568))
* **ci:** document required checks on the default branch ([#612](https://github.com/samzong/Recall/issues/612))


## [1.2.0](https://github.com/samzong/Recall/compare/v1.1.0...v1.2.0) (2026-12-18)


[Back up your index](https://github.com/samzong/Recall/blob/v1.2.0/README.md#back-up-and-restore-the-index) before you run Recall 1.2. Recall 1.1.0 cannot open the upgraded index.
To return to 1.1.0, restore the backup. Changes after the backup stay in the newer index.

### Features

* **tui:** broaden terminal icon detection, CSI 16t Sixel sizing, and shared brand tints ([#541](https://github.com/samzong/Recall/pull/541))
* **export:** stream conversation updates and removals ([#543](https://github.com/samzong/Recall/pull/543))
* **export:** add a runnable post-sync consumer example ([#546](https://github.com/samzong/Recall/pull/546))
* **cli:** expose local session activity and annual usage ([#547](https://github.com/samzong/Recall/pull/547))
* **services:** manage user services for installed extensions ([#550](https://github.com/samzong/Recall/pull/550))
* **export:** wait for committed changes across projects ([#552](https://github.com/samzong/Recall/pull/552))
* **session:** preserve explicit Team retractions for offline replay ([#554](https://github.com/samzong/Recall/pull/554))
* **export:** include session metadata and events in change pages ([#555](https://github.com/samzong/Recall/pull/555))
* **website:** publish the Recall site on GitHub Pages ([#560](https://github.com/samzong/Recall/pull/560))


### Fixes

* **ext:** preserve update sources and select them on install ([#548](https://github.com/samzong/Recall/pull/548))
* **tui:** keep tests from opening the default browser ([#551](https://github.com/samzong/Recall/pull/551))


### Documentation

* **export:** show how to import Recall conversations into an app ([#542](https://github.com/samzong/Recall/pull/542))
* **extensions:** explain package updates and command dispatch ([#545](https://github.com/samzong/Recall/pull/545))
* **extensions:** keep background sync separate from queries ([#553](https://github.com/samzong/Recall/pull/553))
* **readme:** show how to find a past coding decision ([#558](https://github.com/samzong/Recall/pull/558))
* **readme:** show how to find past decisions in English and Chinese ([#559](https://github.com/samzong/Recall/pull/559))


## [1.2.0-rc.1](https://github.com/samzong/Recall/compare/v1.1.0...v1.2.0-rc.1) (2026-12-18)


[Back up your index](https://github.com/samzong/Recall/blob/v1.2.0-rc.1/README.md#back-up-and-restore-the-index) before you run this candidate. Recall 1.1.0 cannot open the upgraded index.
To return to 1.1.0, restore the backup. Changes after the backup stay in the newer index.

### Features

* **tui:** broaden terminal icon detection, CSI 16t Sixel sizing, and shared brand tints ([#541](https://github.com/samzong/Recall/pull/541))
* **export:** stream conversation updates and removals ([#543](https://github.com/samzong/Recall/pull/543))
* **export:** add a runnable post-sync consumer example ([#546](https://github.com/samzong/Recall/pull/546))
* **cli:** expose local session activity and annual usage ([#547](https://github.com/samzong/Recall/pull/547))
* **services:** manage user services for installed extensions ([#550](https://github.com/samzong/Recall/pull/550))
* **export:** wait for committed changes across projects ([#552](https://github.com/samzong/Recall/pull/552))
* **session:** preserve explicit Team retractions for offline replay ([#554](https://github.com/samzong/Recall/pull/554))
* **export:** include session metadata and events in change pages ([#555](https://github.com/samzong/Recall/pull/555))


### Fixes

* **ext:** preserve update sources and select them on install ([#548](https://github.com/samzong/Recall/pull/548))
* **tui:** keep tests from opening the default browser ([#551](https://github.com/samzong/Recall/pull/551))


### Documentation

* **export:** show how to import Recall conversations into an app ([#542](https://github.com/samzong/Recall/pull/542))
* **extensions:** explain package updates and command dispatch ([#545](https://github.com/samzong/Recall/pull/545))
* **extensions:** keep background sync separate from queries ([#553](https://github.com/samzong/Recall/pull/553))


## [1.1.0](https://github.com/samzong/Recall/compare/v1.0.0...v1.1.0) (2026-12-16)


### Features

* **team:** add core additive seams and offline archive install ([#496](https://github.com/samzong/Recall/pull/496))
* **schedule:** add Linux systemd user sync scheduling ([#502](https://github.com/samzong/Recall/pull/502))
* **schedule:** add Windows Task Scheduler sync scheduling ([#503](https://github.com/samzong/Recall/pull/503))
* **release:** build linux arm64 archives ([#507](https://github.com/samzong/Recall/pull/507))
* **tui:** copy self-describing session references ([#515](https://github.com/samzong/Recall/pull/515))
* **session:** expose native binding metadata in session JSON ([#516](https://github.com/samzong/Recall/pull/516))
* **tui:** upgrade session export with Markdown, JSONL, and async writes ([#517](https://github.com/samzong/Recall/pull/517))
* **session:** add session forget tombstones and controlled restore ([#518](https://github.com/samzong/Recall/pull/518))
* **tui:** add cross-search session multi-select and batch actions ([#519](https://github.com/samzong/Recall/pull/519))
* **session:** bridge session delete and trash to managed delete extension ([#520](https://github.com/samzong/Recall/pull/520))
* **tui:** add session forget confirmation and batch forget ([#521](https://github.com/samzong/Recall/pull/521))
* Recall can show icons for all 44 session sources when it detects Kitty graphics or Sixel. It falls back to abbreviations in SSH and tmux sessions. ([#531](https://github.com/samzong/Recall/pull/531), [#534](https://github.com/samzong/Recall/pull/534))


### Fixes

* **usage:** reject fractional and out-of-range token counts ([#487](https://github.com/samzong/Recall/pull/487))
* **sync:** commit event backfill and metadata invalidation atomically ([#489](https://github.com/samzong/Recall/pull/489))
* **mcp:** preserve unrelated host errors during uninstall ([#490](https://github.com/samzong/Recall/pull/490))
* **tui:** open HTML previews without blocking input ([#492](https://github.com/samzong/Recall/pull/492))
* **share:** redact equivalent local path representations ([#491](https://github.com/samzong/Recall/pull/491))
* **extension:** commit active versions before executable mirrors ([#493](https://github.com/samzong/Recall/pull/493))
* **export:** write plain-text session exports atomically ([#486](https://github.com/samzong/Recall/pull/486))
* **copilot-chat:** reject corrupt replay and sparse arrays ([#488](https://github.com/samzong/Recall/pull/488))
* **release:** derive expected schema version in release-smoke ([#498](https://github.com/samzong/Recall/pull/498))
* **schedule:** harden Linux unit resolution and Windows Task Scheduler lifecycle ([#504](https://github.com/samzong/Recall/pull/504))
* **team:** federate target_project file history and guard git lineage ([#506](https://github.com/samzong/Recall/pull/506))
* **sync:** restore native titles and count windows skill paths ([#510](https://github.com/samzong/Recall/pull/510))
* **sync:** reconcile deleted native sessions across primary adapters ([#514](https://github.com/samzong/Recall/pull/514))
* harden post-rc.2 sync, forget, schedule, TUI, and test isolation ([#522](https://github.com/samzong/Recall/pull/522))
* require explicit Y for TUI forget and tighten git head commit window ([#524](https://github.com/samzong/Recall/pull/524))
* **team:** allow large session reads without delaying search ([#530](https://github.com/samzong/Recall/pull/530))
* **tui:** update ui unit tests and clippy deref for icon_slots signature
* **tui:** clear previous sixel icons on redraw, clip popups, and add settings icons
* **tui:** clear retired sixel cells individually and clip icons under all popups
* **tui:** keep terminal replies out of search and fit agent icons to their cells
* **tui:** sharpen agent icons and keep them outside row highlights ([#536](https://github.com/samzong/Recall/pull/536))
* **tui:** restore the generated marker on the agent icon table ([#537](https://github.com/samzong/Recall/pull/537))


### Performance

* **search:** prefetch small indexes for scattered session matches ([#532](https://github.com/samzong/Recall/pull/532))


### Refactors

* remove unreachable scan_for_sync overrides and duplicate helpers ([#523](https://github.com/samzong/Recall/pull/523))


### Documentation

* **extensions:** align dispatch and install diagrams with single-authority state ([#494](https://github.com/samzong/Recall/pull/494))
* **overview:** add bilingual Recall overview briefing deck ([#495](https://github.com/samzong/Recall/pull/495))
* **overview:** upgrade recall-overview to briefing v0.7.0 with PDF export ([#500](https://github.com/samzong/Recall/pull/500))
* **overview:** upgrade recall-overview to briefing v0.8.0 ([#505](https://github.com/samzong/Recall/pull/505))
* **brand:** use the afterimage mark in the README and overview ([#527](https://github.com/samzong/Recall/pull/527))
* **brand:** use transparent marks on the page background ([#528](https://github.com/samzong/Recall/pull/528))
* **icons:** add Codewhale MIT copyright notice
* **brand:** match the readme to the organization logo ([#535](https://github.com/samzong/Recall/pull/535))


## [1.1.0-rc.4](https://github.com/samzong/Recall/compare/v1.1.0-rc.3...v1.1.0-rc.4) (2026-12-16)


### Features

* Recall can show icons for all 44 session sources when it detects Kitty graphics or Sixel. It falls back to abbreviations in SSH and tmux sessions. ([#531](https://github.com/samzong/Recall/pull/531), [#534](https://github.com/samzong/Recall/pull/534))


### Fixes

* **team:** allow large session reads without delaying search ([#530](https://github.com/samzong/Recall/pull/530))
* **tui:** update ui unit tests and clippy deref for icon_slots signature
* **tui:** clear previous sixel icons on redraw, clip popups, and add settings icons
* **tui:** clear retired sixel cells individually and clip icons under all popups
* **tui:** keep terminal replies out of search and fit agent icons to their cells
* **tui:** sharpen agent icons and keep them outside row highlights ([#536](https://github.com/samzong/Recall/pull/536))
* **tui:** restore the generated marker on the agent icon table ([#537](https://github.com/samzong/Recall/pull/537))


### Performance

* **search:** prefetch small indexes for scattered session matches ([#532](https://github.com/samzong/Recall/pull/532))


### Documentation

* **brand:** use the afterimage mark in the README and overview ([#527](https://github.com/samzong/Recall/pull/527))
* **brand:** use transparent marks on the page background ([#528](https://github.com/samzong/Recall/pull/528))
* **icons:** add Codewhale MIT copyright notice
* **brand:** match the readme to the organization logo ([#535](https://github.com/samzong/Recall/pull/535))


## [1.1.0-rc.3](https://github.com/samzong/Recall/compare/v1.1.0-rc.2...v1.1.0-rc.3) (2026-12-16)


### Notes

* **tui:** `Tab` and `Shift+Tab` now select sessions in the session list. Press `Ctrl+F` to open the filter bar.
* **session:** `recall session delete` and `recall session trash` forward to the managed `recall-delete` extension after its initial catalog release.


### Features

* **schedule:** add Linux systemd user sync scheduling ([#502](https://github.com/samzong/Recall/issues/502))
* **schedule:** add Windows Task Scheduler sync scheduling ([#503](https://github.com/samzong/Recall/issues/503))
* **release:** build linux arm64 archives ([#507](https://github.com/samzong/Recall/issues/507))
* **tui:** copy self-describing session references ([#515](https://github.com/samzong/Recall/issues/515))
* **session:** expose native binding metadata in session JSON ([#516](https://github.com/samzong/Recall/issues/516))
* **tui:** upgrade session export with Markdown, JSONL, and async writes ([#517](https://github.com/samzong/Recall/issues/517))
* **session:** add session forget tombstones and controlled restore ([#518](https://github.com/samzong/Recall/issues/518))
* **tui:** add cross-search session multi-select and batch actions ([#519](https://github.com/samzong/Recall/issues/519))
* **session:** bridge session delete and trash to managed delete extension ([#520](https://github.com/samzong/Recall/issues/520))
* **tui:** add session forget confirmation and batch forget ([#521](https://github.com/samzong/Recall/issues/521))


### Fixes

* **schedule:** harden Linux unit resolution and Windows Task Scheduler lifecycle ([#504](https://github.com/samzong/Recall/issues/504))
* **team:** federate target_project file history and guard git lineage ([#506](https://github.com/samzong/Recall/issues/506))
* **sync:** restore native titles and count windows skill paths ([#510](https://github.com/samzong/Recall/issues/510))
* **sync:** reconcile deleted native sessions across primary adapters ([#514](https://github.com/samzong/Recall/issues/514))
* harden post-rc.2 sync, forget, schedule, TUI, and test isolation ([#522](https://github.com/samzong/Recall/issues/522))
* require explicit Y for TUI forget and tighten git head commit window ([#524](https://github.com/samzong/Recall/issues/524))


### Refactors

* remove unreachable scan_for_sync overrides and duplicate helpers ([#523](https://github.com/samzong/Recall/issues/523))


### Documentation

* **overview:** upgrade recall-overview to briefing v0.7.0 with PDF export ([#500](https://github.com/samzong/Recall/issues/500))
* **overview:** upgrade recall-overview to briefing v0.8.0 ([#505](https://github.com/samzong/Recall/issues/505))


## [1.1.0-rc.2](https://github.com/samzong/Recall/compare/v1.1.0-rc.1...v1.1.0-rc.2) (2026-12-12)


### Fixes

* **release:** derive expected schema version in release-smoke ([#498](https://github.com/samzong/Recall/issues/498))


### Documentation

* **overview:** add bilingual Recall overview briefing deck ([#495](https://github.com/samzong/Recall/issues/495))


## [1.1.0-rc.1](https://github.com/samzong/Recall/compare/v1.0.0...v1.1.0-rc.1) (2026-12-11)


### Features

* **team:** add core additive seams and offline archive install ([#496](https://github.com/samzong/Recall/issues/496))


### Fixes

* **usage:** reject fractional and out-of-range token counts ([#487](https://github.com/samzong/Recall/issues/487))
* **sync:** commit event backfill and metadata invalidation atomically ([#489](https://github.com/samzong/Recall/issues/489))
* **mcp:** preserve unrelated host errors during uninstall ([#490](https://github.com/samzong/Recall/issues/490))
* **tui:** open HTML previews without blocking input ([#492](https://github.com/samzong/Recall/issues/492))
* **share:** redact equivalent local path representations ([#491](https://github.com/samzong/Recall/issues/491))
* **extension:** commit active versions before executable mirrors ([#493](https://github.com/samzong/Recall/issues/493))
* **export:** write plain-text session exports atomically ([#486](https://github.com/samzong/Recall/issues/486))
* **copilot-chat:** reject corrupt replay and sparse arrays ([#488](https://github.com/samzong/Recall/issues/488))


### Documentation

* **extensions:** align dispatch and install diagrams with single-authority state ([#494](https://github.com/samzong/Recall/issues/494))


## [1.0.0](https://github.com/samzong/Recall/compare/v0.7.0...v1.0.0) (2026-12-09)


### ⚠ BREAKING CHANGES

* **cli:** remove deprecated --repo flag and legacy source config ([#417](https://github.com/samzong/Recall/issues/417))
* remove semantic search and background worker ([#452](https://github.com/samzong/Recall/issues/452))


### Features

* **calibrate:** add compaction window advice extension ([#352](https://github.com/samzong/Recall/issues/352))
* **export:** expose core scope and multi-source selection ([#357](https://github.com/samzong/Recall/issues/357))
* **adapters:** index antigravity desktop sessions ([#362](https://github.com/samzong/Recall/issues/362))
* **mcp:** bound inline response bytes and harden input parsing ([#364](https://github.com/samzong/Recall/issues/364))
* **usage:** add per-project usage, over-time charts, and wrapped cards ([#370](https://github.com/samzong/Recall/issues/370))
* **share:** bundle related subagent and peer sessions ([#372](https://github.com/samzong/Recall/issues/372))
* **usage:** collect antigravity desktop, cli, and acp token usage ([#376](https://github.com/samzong/Recall/issues/376))
* **codex:** decode .jsonl.zst archived rollouts ([#381](https://github.com/samzong/Recall/issues/381))
* **usage:** index effort and report context buckets in calibrate ([#410](https://github.com/samzong/Recall/issues/410))
* **adapters:** index openclaude sessions ([#421](https://github.com/samzong/Recall/issues/421))
* **adapters:** add Prime Agent sessions ([#422](https://github.com/samzong/Recall/issues/422))
* **adapters:** index codewhale sessions ([#432](https://github.com/samzong/Recall/issues/432))
* **adapters:** add gajae-code sessions ([#433](https://github.com/samzong/Recall/issues/433))
* **adapters:** index cherry studio agent sessions ([#434](https://github.com/samzong/Recall/issues/434))
* **adapters:** add Kimchi sessions ([#435](https://github.com/samzong/Recall/issues/435))
* **adapters:** add senpi sessions ([#436](https://github.com/samzong/Recall/issues/436))
* **adapters:** add mistral vibe sessions ([#420](https://github.com/samzong/Recall/issues/420))
* **adapters:** add observed token usage for chat and task adapters ([#440](https://github.com/samzong/Recall/issues/440))
* **tui:** preview session bundles from search preview and detail ([#460](https://github.com/samzong/Recall/issues/460))
* **sync:** cache file scans and publish remote journals ([#476](https://github.com/samzong/Recall/issues/476))


### Fixes

* **extensions:** declare r2 transport version in catalog ([#356](https://github.com/samzong/Recall/issues/356))
* **usage:** centralize deduplication in store ([#358](https://github.com/samzong/Recall/issues/358))
* **db:** migrate trigram schema before background backfill ([#359](https://github.com/samzong/Recall/issues/359))
* **calibrate:** use opt-in core usage ownership ([#361](https://github.com/samzong/Recall/issues/361))
* **adapters:** log missing kimi-code session directories at debug ([#369](https://github.com/samzong/Recall/issues/369))
* **adapters:** index subagent transcripts, hierarchy, and titles ([#371](https://github.com/samzong/Recall/issues/371))
* **usage:** eliminate query latency and sync contention ([#373](https://github.com/samzong/Recall/issues/373))
* **usage:** harden ownership dedup, overflow safety, copilot reasoning, and v22 schema ([#378](https://github.com/samzong/Recall/issues/378))
* **antigravity,gemini:** guard null gen_metadata, display_label, and GEMINI_CLI_HOME ([#380](https://github.com/samzong/Recall/issues/380))
* **grok:** prefer logs/unified.jsonl and preserve compaction-drop usage ([#382](https://github.com/samzong/Recall/issues/382))
* **adapters:** prevent auxiliary metadata errors from dropping usage sessions ([#384](https://github.com/samzong/Recall/issues/384))
* **usage:** check cursor WAL mtime, infer qoder provider, and clarify usage docs ([#383](https://github.com/samzong/Recall/issues/383))
* **grok:** extract turn_completed usage and reconcile unified logs ([#387](https://github.com/samzong/Recall/issues/387))
* **codex:** reconcile fork prefixes, continuation segments, and compaction usage ([#388](https://github.com/samzong/Recall/issues/388))
* **mcp:** enforce inline byte budgets and preserve index errors ([#389](https://github.com/samzong/Recall/issues/389))
* **cli:** enforce action json purity and session list pagination guards ([#390](https://github.com/samzong/Recall/issues/390))
* **tui:** bound popups and discard stale search responses ([#391](https://github.com/samzong/Recall/issues/391))
* **release:** harden builds, extension metadata, and host ([#393](https://github.com/samzong/Recall/issues/393))
* **adapters:** restore session timestamps and guard malformed input ([#392](https://github.com/samzong/Recall/issues/392))
* **core:** isolate git identity and validate usage and imports ([#397](https://github.com/samzong/Recall/issues/397))
* **db:** serialize writes and reject stale embeddings ([#394](https://github.com/samzong/Recall/issues/394))
* **sync:** purge excluded sessions and order remote delta uploads ([#404](https://github.com/samzong/Recall/issues/404))
* **share:** gate credentials and sanitize rendered paths ([#403](https://github.com/samzong/Recall/issues/403))
* **adapters:** restore Amp sync and current session resolution ([#406](https://github.com/samzong/Recall/issues/406))
* **tui:** load conversations asynchronously and defer previews ([#408](https://github.com/samzong/Recall/issues/408))
* **extensions:** align manifests and Chinese scope signals ([#407](https://github.com/samzong/Recall/issues/407))
* **search:** recover filtered vectors and CJK matches ([#405](https://github.com/samzong/Recall/issues/405))
* **cli:** preserve indexes and enforce boundary contracts ([#411](https://github.com/samzong/Recall/issues/411))
* **semantic:** restore automatic upgrades of older indexes ([#412](https://github.com/samzong/Recall/issues/412))
* **tui:** clear stuck semantic status when embeddings fail ([#414](https://github.com/samzong/Recall/issues/414))
* preserve full antigravity logs and preview mermaid ([#418](https://github.com/samzong/Recall/issues/418))
* **adapters:** preserve vibe legacy child usage and document gate limits ([#439](https://github.com/samzong/Recall/issues/439))
* **ci:** probe extensions/bin in local release smoke ([#443](https://github.com/samzong/Recall/issues/443))
* **schedule:** wait for launchd teardown before reloading ([#445](https://github.com/samzong/Recall/issues/445))
* preserve read budgets and report partial sync failures ([#447](https://github.com/samzong/Recall/issues/447))
* **adapters:** isolate source failures and decode workspace paths ([#446](https://github.com/samzong/Recall/issues/446))
* **share:** scan public fields and decoded credentials ([#448](https://github.com/samzong/Recall/issues/448))
* **release:** align docs and stable changelog generation ([#449](https://github.com/samzong/Recall/issues/449))
* **share,cursor:** harden credential scan and isolate workspaceStorage ([#454](https://github.com/samzong/Recall/issues/454))
* **skill:** upgrade kitup to 0.1.6 and align skill audit roots ([#456](https://github.com/samzong/Recall/issues/456))
* **share:** unwrap non-web markdown links in rendered html ([#458](https://github.com/samzong/Recall/issues/458))
* **tui:** fit session list titles within pane width ([#459](https://github.com/samzong/Recall/issues/459))


### Performance

* **search:** index short terms before reading message bodies ([#467](https://github.com/samzong/Recall/issues/467))
* **remote:** bound format upgrades and prepare pending sessions ([#470](https://github.com/samzong/Recall/issues/470))
* **search:** batch hydration and stream session exports ([#471](https://github.com/samzong/Recall/issues/471))
* **db:** index sessions by activity time ([#472](https://github.com/samzong/Recall/issues/472))
* **db:** write session event changes incrementally ([#473](https://github.com/samzong/Recall/issues/473))
* **db:** move event payloads into compressed cold rows ([#474](https://github.com/samzong/Recall/issues/474))
* **db:** project remote synchronization metadata ([#475](https://github.com/samzong/Recall/issues/475))
* **db:** rebuild the short index with lean storage ([#477](https://github.com/samzong/Recall/issues/477))
* **sync:** cache scans with active sessions and interleave backfills ([#479](https://github.com/samzong/Recall/issues/479))
* **remote:** use journal fast path between daily full enumerations ([#481](https://github.com/samzong/Recall/issues/481))


### Refactors

* **remote:** match parent links by stable keys ([#355](https://github.com/samzong/Recall/issues/355))
* remove dead helpers, duplicate checks, and dual-truth state ([#415](https://github.com/samzong/Recall/issues/415))
* **extensions:** move official packages to recall-org ([#462](https://github.com/samzong/Recall/issues/462))
* **sync:** skip unchanged host observation writes ([#469](https://github.com/samzong/Recall/issues/469))


### Documentation

* **calibrate:** scope magpie notice to ported code ([#354](https://github.com/samzong/Recall/issues/354))
* **cli:** document multi-source filters ([#360](https://github.com/samzong/Recall/issues/360))
* **skill:** inline recall mcp signatures and 8.8 kb budgets ([#363](https://github.com/samzong/Recall/issues/363))
* **readme:** list prime agent in supported sources ([#437](https://github.com/samzong/Recall/issues/437))
* **readme:** list gjc, kimchi, and senpi in supported sources ([#438](https://github.com/samzong/Recall/issues/438))
* **remote-transport:** align standalone release boundary ([#464](https://github.com/samzong/Recall/issues/464))


## [1.0.0-rc.9](https://github.com/samzong/Recall/compare/v1.0.0-rc.8...v1.0.0-rc.9) (2026-12-08)


### Performance

* **remote:** use journal fast path between daily full enumerations ([#481](https://github.com/samzong/Recall/issues/481))


## [1.0.0-rc.8](https://github.com/samzong/Recall/compare/v1.0.0-rc.7...v1.0.0-rc.8) (2026-12-08)


### Performance

* **sync:** cache scans with active sessions and interleave backfills ([#479](https://github.com/samzong/Recall/issues/479))


## [1.0.0-rc.7](https://github.com/samzong/Recall/compare/v1.0.0-rc.6...v1.0.0-rc.7) (2026-12-08)


### Features

* **sync:** cache file scans and publish remote journals ([#476](https://github.com/samzong/Recall/issues/476))


### Performance

* **search:** index short terms before reading message bodies ([#467](https://github.com/samzong/Recall/issues/467))
* **remote:** bound format upgrades and prepare pending sessions ([#470](https://github.com/samzong/Recall/issues/470))
* **search:** batch hydration and stream session exports ([#471](https://github.com/samzong/Recall/issues/471))
* **db:** index sessions by activity time ([#472](https://github.com/samzong/Recall/issues/472))
* **db:** write session event changes incrementally ([#473](https://github.com/samzong/Recall/issues/473))
* **db:** move event payloads into compressed cold rows ([#474](https://github.com/samzong/Recall/issues/474))
* **db:** project remote synchronization metadata ([#475](https://github.com/samzong/Recall/issues/475))
* **db:** rebuild the short index with lean storage ([#477](https://github.com/samzong/Recall/issues/477))


### Refactors

* **sync:** skip unchanged host observation writes ([#469](https://github.com/samzong/Recall/issues/469))


## [1.0.0-rc.6](https://github.com/samzong/Recall/compare/v1.0.0-rc.5...v1.0.0-rc.6) (2026-12-04)


### Features

* **tui:** preview session bundles from search preview and detail ([#460](https://github.com/samzong/Recall/issues/460))


### Fixes

* **skill:** upgrade kitup to 0.1.6 and align skill audit roots ([#456](https://github.com/samzong/Recall/issues/456))
* **share:** unwrap non-web markdown links in rendered html ([#458](https://github.com/samzong/Recall/issues/458))
* **tui:** fit session list titles within pane width ([#459](https://github.com/samzong/Recall/issues/459))


### Refactors

* **extensions:** move official packages to recall-org ([#462](https://github.com/samzong/Recall/issues/462))


### Documentation

* **remote-transport:** align standalone release boundary ([#464](https://github.com/samzong/Recall/issues/464))


## [1.0.0-rc.5](https://github.com/samzong/Recall/compare/v1.0.0-rc.4...v1.0.0-rc.5) (2026-12-02)


### ⚠ BREAKING CHANGES

* remove semantic search and background worker ([#452](https://github.com/samzong/Recall/issues/452))


### Fixes

* **share,cursor:** harden credential scan and isolate workspaceStorage ([#454](https://github.com/samzong/Recall/issues/454))


## [1.0.0-rc.4](https://github.com/samzong/Recall/compare/v1.0.0-rc.3...v1.0.0-rc.4) (2026-12-02)


### Fixes

* **ci:** probe extensions/bin in local release smoke ([#443](https://github.com/samzong/Recall/issues/443))
* **schedule:** wait for launchd teardown before reloading ([#445](https://github.com/samzong/Recall/issues/445))
* preserve read budgets and report partial sync failures ([#447](https://github.com/samzong/Recall/issues/447))
* **adapters:** isolate source failures and decode workspace paths ([#446](https://github.com/samzong/Recall/issues/446))
* **share:** scan public fields and decoded credentials ([#448](https://github.com/samzong/Recall/issues/448))
* **release:** align docs and stable changelog generation ([#449](https://github.com/samzong/Recall/issues/449))


## [1.0.0-rc.3](https://github.com/samzong/Recall/compare/v1.0.0-rc.2...v1.0.0-rc.3) (2026-12-01)


### ⚠ BREAKING CHANGES

* **cli:** remove deprecated --repo flag and legacy source config ([#417](https://github.com/samzong/Recall/issues/417))


### Features

* **usage:** index effort and report context buckets in calibrate ([#410](https://github.com/samzong/Recall/issues/410))
* **adapters:** index openclaude sessions ([#421](https://github.com/samzong/Recall/issues/421))
* **adapters:** add Prime Agent sessions ([#422](https://github.com/samzong/Recall/issues/422))
* **adapters:** index codewhale sessions ([#432](https://github.com/samzong/Recall/issues/432))
* **adapters:** add gajae-code sessions ([#433](https://github.com/samzong/Recall/issues/433))
* **adapters:** index cherry studio agent sessions ([#434](https://github.com/samzong/Recall/issues/434))
* **adapters:** add Kimchi sessions ([#435](https://github.com/samzong/Recall/issues/435))
* **adapters:** add senpi sessions ([#436](https://github.com/samzong/Recall/issues/436))
* **adapters:** add mistral vibe sessions ([#420](https://github.com/samzong/Recall/issues/420))
* **adapters:** add observed token usage for chat and task adapters ([#440](https://github.com/samzong/Recall/issues/440))


### Fixes

* **cli:** preserve indexes and enforce boundary contracts ([#411](https://github.com/samzong/Recall/issues/411))
* **semantic:** restore automatic upgrades of older indexes ([#412](https://github.com/samzong/Recall/issues/412))
* **tui:** clear stuck semantic status when embeddings fail ([#414](https://github.com/samzong/Recall/issues/414))
* preserve full antigravity logs and preview mermaid ([#418](https://github.com/samzong/Recall/issues/418))
* **adapters:** preserve vibe legacy child usage and document gate limits ([#439](https://github.com/samzong/Recall/issues/439))


### Refactors

* remove dead helpers, duplicate checks, and dual-truth state ([#415](https://github.com/samzong/Recall/issues/415))


### Documentation

* **readme:** list prime agent in supported sources ([#437](https://github.com/samzong/Recall/issues/437))
* **readme:** list gjc, kimchi, and senpi in supported sources ([#438](https://github.com/samzong/Recall/issues/438))


## [1.0.0-rc.2](https://github.com/samzong/Recall/compare/v1.0.0-rc.1...v1.0.0-rc.2) (2026-11-28)


### Features

* **usage:** add per-project usage, over-time charts, and wrapped cards ([#370](https://github.com/samzong/Recall/issues/370))
* **share:** bundle related subagent and peer sessions ([#372](https://github.com/samzong/Recall/issues/372))
* **usage:** collect antigravity desktop, cli, and acp token usage ([#376](https://github.com/samzong/Recall/issues/376))
* **codex:** decode .jsonl.zst archived rollouts ([#381](https://github.com/samzong/Recall/issues/381))


### Fixes

* **adapters:** log missing kimi-code session directories at debug ([#369](https://github.com/samzong/Recall/issues/369))
* **adapters:** index subagent transcripts, hierarchy, and titles ([#371](https://github.com/samzong/Recall/issues/371))
* **usage:** eliminate query latency and sync contention ([#373](https://github.com/samzong/Recall/issues/373))
* **usage:** harden ownership dedup, overflow safety, copilot reasoning, and v22 schema ([#378](https://github.com/samzong/Recall/issues/378))
* **antigravity,gemini:** guard null gen_metadata, display_label, and GEMINI_CLI_HOME ([#380](https://github.com/samzong/Recall/issues/380))
* **grok:** prefer logs/unified.jsonl and preserve compaction-drop usage ([#382](https://github.com/samzong/Recall/issues/382))
* **adapters:** prevent auxiliary metadata errors from dropping usage sessions ([#384](https://github.com/samzong/Recall/issues/384))
* **usage:** check cursor WAL mtime, infer qoder provider, and clarify usage docs ([#383](https://github.com/samzong/Recall/issues/383))
* **grok:** extract turn_completed usage and reconcile unified logs ([#387](https://github.com/samzong/Recall/issues/387))
* **codex:** reconcile fork prefixes, continuation segments, and compaction usage ([#388](https://github.com/samzong/Recall/issues/388))
* **mcp:** enforce inline byte budgets and preserve index errors ([#389](https://github.com/samzong/Recall/issues/389))
* **cli:** enforce action json purity and session list pagination guards ([#390](https://github.com/samzong/Recall/issues/390))
* **tui:** bound popups and discard stale search responses ([#391](https://github.com/samzong/Recall/issues/391))
* **release:** harden builds, extension metadata, and host ([#393](https://github.com/samzong/Recall/issues/393))
* **adapters:** restore session timestamps and guard malformed input ([#392](https://github.com/samzong/Recall/issues/392))
* **core:** isolate git identity and validate usage and imports ([#397](https://github.com/samzong/Recall/issues/397))
* **db:** serialize writes and reject stale embeddings ([#394](https://github.com/samzong/Recall/issues/394))
* **sync:** purge excluded sessions and order remote delta uploads ([#404](https://github.com/samzong/Recall/issues/404))
* **share:** gate credentials and sanitize rendered paths ([#403](https://github.com/samzong/Recall/issues/403))
* **adapters:** restore Amp sync and current session resolution ([#406](https://github.com/samzong/Recall/issues/406))
* **tui:** load conversations asynchronously and defer previews ([#408](https://github.com/samzong/Recall/issues/408))
* **extensions:** align manifests and Chinese scope signals ([#407](https://github.com/samzong/Recall/issues/407))
* **search:** recover filtered vectors and CJK matches ([#405](https://github.com/samzong/Recall/issues/405))


### Known limitations

* Unflagged `recall export` and `recall session export` keep raw JSONL output for extension compatibility. Pass `--reject-secrets` to refuse detected credentials, or scrub exports with `recall publish`.
* Chinese queries with only 1-to-2 character terms scan message content directly. Supplemental CJK scans examine at most 8 short terms or 64 fallback trigrams.

## [1.0.0-rc.1](https://github.com/samzong/Recall/compare/v0.7.0...v1.0.0-rc.1) (2026-11-25)


### Features

* **calibrate:** add compaction window advice extension ([#352](https://github.com/samzong/Recall/issues/352))
* **export:** expose core scope and multi-source selection ([#357](https://github.com/samzong/Recall/issues/357))
* **adapters:** index antigravity desktop sessions ([#362](https://github.com/samzong/Recall/issues/362))
* **mcp:** bound inline response bytes and harden input parsing ([#364](https://github.com/samzong/Recall/issues/364))


### Fixes

* **extensions:** preserve prerelease precedence and reject unmet minimum core versions.
* **db:** reject newer index schemas before changing the database.
* **release:** accept the default squash title and check CLI, MCP, and extension contracts.

* **extensions:** declare r2 transport version in catalog ([#356](https://github.com/samzong/Recall/issues/356))
* **usage:** centralize deduplication in store ([#358](https://github.com/samzong/Recall/issues/358))
* **db:** migrate trigram schema before background backfill ([#359](https://github.com/samzong/Recall/issues/359))
* **calibrate:** use opt-in core usage ownership ([#361](https://github.com/samzong/Recall/issues/361))


### Refactors

* **remote:** match parent links by stable keys ([#355](https://github.com/samzong/Recall/issues/355))


### Documentation

* **calibrate:** scope magpie notice to ported code ([#354](https://github.com/samzong/Recall/issues/354))
* **cli:** document multi-source filters ([#360](https://github.com/samzong/Recall/issues/360))
* **skill:** inline recall mcp signatures and 8.8 kb budgets ([#363](https://github.com/samzong/Recall/issues/363))


### Known limitations

* Share and export do not scan session content for secrets ([#190](https://github.com/samzong/Recall/issues/190)). Review content before publishing it.
* Space-free Chinese and mixed Chinese/Latin search still have open recall limitations ([#347](https://github.com/samzong/Recall/issues/347), [#348](https://github.com/samzong/Recall/issues/348)).

## [0.7.0](https://github.com/samzong/Recall/compare/v0.6.7...v0.7.0) (2026-11-08)


### ⚠ BREAKING CHANGES

* **semantic:** make semantic search opt-in ([#350](https://github.com/samzong/Recall/issues/350))


### Features

* **semantic:** allow disabling semantic indexing and search ([#346](https://github.com/samzong/Recall/issues/346))


### Fixes

* **search:** keep hyphenated query terms as adjacent phrases ([#341](https://github.com/samzong/Recall/issues/341))
* **deps:** resolve markdown and zip security advisories ([#342](https://github.com/samzong/Recall/issues/342))
* **skill:** follow scratch directory rules for share summaries ([#344](https://github.com/samzong/Recall/issues/344))


### Refactors

* split oversized modules below size gate ([#349](https://github.com/samzong/Recall/issues/349))

## Upgrade note

Semantic indexing and search now default to off. After upgrading, run
`recall semantic enable` to restore semantic search and index queued sessions.
If the model is not cached, the background indexer first downloads about
465 MiB.


## [0.6.7](https://github.com/samzong/Recall/compare/v0.6.6...v0.6.7) (2026-10-30)


### Fixes

* **remote:** compress locally cached revision bodies ([#336](https://github.com/samzong/Recall/issues/336))


### Performance

* **remote:** make prepare and merge incremental ([#337](https://github.com/samzong/Recall/issues/337))
* **remote:** upload compressed revisions as parent deltas ([#338](https://github.com/samzong/Recall/issues/338))
* **sync:** skip git probes for missing session directories ([#339](https://github.com/samzong/Recall/issues/339))

## Upgrade note

Upgrade every host that synchronizes with a remote library before any host runs
`recall remote sync` with 0.6.7. This release uploads new revisions as
`.json.zst` and `.delta-<parent>.zst` objects. Recall 0.6.6 and earlier stop
with `invalid remote object name` when the library contains these objects.
Objects that earlier versions uploaded stay unchanged and remain readable.

The first remote sync after the upgrade rebuilds snapshots for every session in
the upload scope, so it takes longer than later runs. After 0.6.7 caches a
compressed object, Recall 0.6.6 and earlier fail `recall remote sync` and
`recall session show` for the affected sessions.


## [0.6.6](https://github.com/samzong/Recall/compare/v0.6.5...v0.6.6) (2026-10-30)


### Features

* **extensions:** add OpenDAL storage provider ([#325](https://github.com/samzong/Recall/issues/325))
* **adapters:** index rx-agent sessions ([#331](https://github.com/samzong/Recall/issues/331))


### Fixes

* **deps:** clear markdown and zstd audit failures ([#332](https://github.com/samzong/Recall/issues/332))
* **remote:** avoid sorting revision bodies on disk ([#333](https://github.com/samzong/Recall/issues/333))


## [0.6.5](https://github.com/samzong/Recall/compare/v0.6.4...v0.6.5) (2026-10-24)


### Features

* **remote:** support managed storage provider extensions ([#326](https://github.com/samzong/Recall/issues/326))


## [0.6.4](https://github.com/samzong/Recall/compare/v0.6.3...v0.6.4) (2026-10-23)


### Features

* **adapters:** add JetBrains Junie session adapter ([#303](https://github.com/samzong/Recall/issues/303))
* **adapters:** add Zed agent thread adapter ([#304](https://github.com/samzong/Recall/issues/304))
* **adapters:** add Qoder session adapter ([#305](https://github.com/samzong/Recall/issues/305))
* **adapters:** add Warp agent conversation adapter ([#306](https://github.com/samzong/Recall/issues/306))
* **adapters:** record Devin tool calls as session events ([#308](https://github.com/samzong/Recall/issues/308))
* **sync:** add macos launchd sync scheduling ([#309](https://github.com/samzong/Recall/issues/309))
* **remote:** add launchd sync scheduling ([#315](https://github.com/samzong/Recall/issues/315))


### Fixes

* **deps:** restore dependency audit with zip 9 ([#314](https://github.com/samzong/Recall/issues/314))
* **opencode:** import parent links and read 2.1.0 session storage ([#317](https://github.com/samzong/Recall/issues/317))


### Performance

* **remote:** download remote objects concurrently ([#321](https://github.com/samzong/Recall/issues/321))


### Refactors

* **schedule:** always render launchd environment variables ([#319](https://github.com/samzong/Recall/issues/319))


### Documentation

* **changelog:** drop rx entries from the v0.6.3 notes ([#278](https://github.com/samzong/Recall/issues/278))


## [0.6.3](https://github.com/samzong/Recall/compare/v0.6.2...v0.6.3) (2026-10-07)


### Features

* **sync:** refresh a single native session ([#270](https://github.com/samzong/Recall/issues/270))
* **adapters:** add Devin CLI session adapter ([#271](https://github.com/samzong/Recall/issues/271))
* **adapters:** add Muse Code session adapter ([#275](https://github.com/samzong/Recall/issues/275))
* **adapters:** add CodeBuddy Code session adapter ([#276](https://github.com/samzong/Recall/issues/276))
* **adapters:** add TRAE CLI session adapter ([#277](https://github.com/samzong/Recall/issues/277))


### Fixes

* **sync:** quiet unstable skips and serialize log output ([#268](https://github.com/samzong/Recall/issues/268))
* **adapters:** index all Devin sessions from sessions.db ([#272](https://github.com/samzong/Recall/issues/272))
* **makefile:** strip header dashes from make help in C locale ([#273](https://github.com/samzong/Recall/issues/273))
* **sync:** stream file-scan sessions to bound sync memory ([#274](https://github.com/samzong/Recall/issues/274))


### Refactors

* extract rx into standalone repository


## [0.6.2](https://github.com/samzong/Recall/compare/v0.6.1...v0.6.2) (2026-09-20)


### ⚠ BREAKING CHANGES

* **rx:** give hosted launches native permission injection ([#266](https://github.com/samzong/Recall/issues/266))


## [0.6.1](https://github.com/samzong/Recall/compare/v0.6.0...v0.6.1) (2026-09-20)


### ⚠ BREAKING CHANGES

* **rx:** stop redirecting harness homes in hosted mode ([#257](https://github.com/samzong/Recall/issues/257))


### Features

* **adapters:** add MiniMax Code session adapter ([#263](https://github.com/samzong/Recall/issues/263))
* **publish:** add the session publishing extension ([#264](https://github.com/samzong/Recall/issues/264))


### Fixes

* **rx:** drop --legacy-peer-deps from dsh install ([#258](https://github.com/samzong/Recall/issues/258))
* **rx:** isolate dsh launch overlay per provider ([#259](https://github.com/samzong/Recall/issues/259))
* **rx:** cascade-clean rx-owned harness residue on logout ([#262](https://github.com/samzong/Recall/issues/262))


### Refactors

* **rx:** consolidate shared logic and split modules ([#260](https://github.com/samzong/Recall/issues/260))
* **core:** consolidate parsers and state ownership ([#261](https://github.com/samzong/Recall/issues/261))


## [0.6.0](https://github.com/samzong/Recall/compare/v0.5.9...v0.6.0) (2026-09-07)


### ⚠ BREAKING CHANGES

* **usage:** fold stats card into usage --card ([#254](https://github.com/samzong/Recall/issues/254))


### Features

* **mcp:** add antigravity mcp host ([#236](https://github.com/samzong/Recall/issues/236))
* **session:** handoff via pointer and installed adapters ([#237](https://github.com/samzong/Recall/issues/237))
* **mcp:** add grok MCP host ([#238](https://github.com/samzong/Recall/issues/238))
* **tui:** add manual session sync ([#239](https://github.com/samzong/Recall/issues/239))
* **search:** add anchored message retrieval ([#241](https://github.com/samzong/Recall/issues/241))
* **extension:** add Cloudflare R2 remote transport ([#252](https://github.com/samzong/Recall/issues/252))
* **remote:** report sync progress and upload objects concurrently ([#255](https://github.com/samzong/Recall/issues/255))


### Fixes

* **rx:** preserve pi credentials and malformed provider state ([#242](https://github.com/samzong/Recall/issues/242))
* **rx:** tolerate out-of-range update timestamps ([#243](https://github.com/samzong/Recall/issues/243))
* **rx:** respect shell completion argument contexts ([#244](https://github.com/samzong/Recall/issues/244))
* **rx:** serialize provider updates and align provider selection ([#245](https://github.com/samzong/Recall/issues/245))
* **rx:** preserve hosted routes and native launch inputs ([#246](https://github.com/samzong/Recall/issues/246))
* **rx:** enforce provider catalog admission contracts ([#247](https://github.com/samzong/Recall/issues/247))
* **rx:** preserve active native catalog identities ([#249](https://github.com/samzong/Recall/issues/249))
* **remote:** release upload queue lock before transfer ([#256](https://github.com/samzong/Recall/issues/256))


### Refactors

* **rx:** remove unreachable dsh shell installer spec ([#248](https://github.com/samzong/Recall/issues/248))
* **history:** simplify native file evidence ingestion ([#250](https://github.com/samzong/Recall/issues/250))


### Documentation

* **agents:** simplify guidance and repair skill workflows ([#240](https://github.com/samzong/Recall/issues/240))
* **publishing:** define session dataset publication design ([#251](https://github.com/samzong/Recall/issues/251))


## [0.5.9](https://github.com/samzong/Recall/compare/v0.5.8...v0.5.9) (2026-09-03)


### Features

* **share:** add list and unpublish for published pages ([#210](https://github.com/samzong/Recall/issues/210))
* **recall:** add session continuation fallback ([#212](https://github.com/samzong/Recall/issues/212))
* **mcp:** expose session provenance ([#215](https://github.com/samzong/Recall/issues/215))
* **share:** improve session preview experience ([#219](https://github.com/samzong/Recall/issues/219))
* **mcp:** exclude the current session from discovery ([#224](https://github.com/samzong/Recall/issues/224))
* **events:** preserve structured tool event relationships ([#226](https://github.com/samzong/Recall/issues/226))
* **share:** render structured tool timelines ([#227](https://github.com/samzong/Recall/issues/227))
* **adapters:** add droid source adapter ([#232](https://github.com/samzong/Recall/issues/232))
* **adapters:** add Amp source adapter ([#231](https://github.com/samzong/Recall/issues/231))
* **adapters:** add OpenHands source adapter ([#229](https://github.com/samzong/Recall/issues/229))
* **mcp:** add cursor-agent MCP host ([#235](https://github.com/samzong/Recall/issues/235))


### Fixes

* **search:** preserve tokenizer migration compatibility ([#181](https://github.com/samzong/Recall/issues/181))
* **wrapped:** align metrics with indexed session data ([#214](https://github.com/samzong/Recall/issues/214))
* **kimi:** reject unstable composite snapshots ([#216](https://github.com/samzong/Recall/issues/216))
* **sync:** reconcile stale sessions safely ([#217](https://github.com/samzong/Recall/issues/217))
* **sync:** preserve session ids across refreshes ([#218](https://github.com/samzong/Recall/issues/218))
* **sync:** defer file-scan metadata writes ([#221](https://github.com/samzong/Recall/issues/221))
* **acceptance:** enforce search and release invariants ([#233](https://github.com/samzong/Recall/issues/233))
* **adapters:** recover sessions across storage formats ([#234](https://github.com/samzong/Recall/issues/234))


### Performance

* **sync:** stop event payload write amplification and show progress ([#211](https://github.com/samzong/Recall/issues/211))


### Refactors

* **sync:** restrict adapters to immutable sync context ([#222](https://github.com/samzong/Recall/issues/222))
* **rx:** simplify launcher internals ([#225](https://github.com/samzong/Recall/issues/225))

## Upgrade note

Before using `recall powercontext backfill` with a Recall release that exports
schema v6, run `recall ext upgrade powercontext` and verify that
`recall ext list` shows version 0.1.1 or later. `recall-powercontext` 0.1.0
accepts only schema v5.

## [0.5.8](https://github.com/samzong/Recall/compare/v0.5.7...v0.5.8) (2026-09-01)


### Features

* **mcp:** add file_history tool with per-file patch events ([#192](https://github.com/samzong/Recall/issues/192))
* **adapters:** index Cursor Agent CLI store.db sessions ([#195](https://github.com/samzong/Recall/issues/195))
* **adapters:** index Qwen Code project chat JSONL sessions ([#196](https://github.com/samzong/Recall/issues/196))
* **adapters:** index Kilo Code CLI kilo.db sessions ([#197](https://github.com/samzong/Recall/issues/197))
* **adapters:** index Crush project crush.db sessions ([#198](https://github.com/samzong/Recall/issues/198))
* **adapters:** index MiMo Code mimocode.db sessions ([#199](https://github.com/samzong/Recall/issues/199))
* **adapters:** index ZCode cli/db.sqlite sessions ([#200](https://github.com/samzong/Recall/issues/200))
* **adapters:** index OMP session JSONL ([#201](https://github.com/samzong/Recall/issues/201))
* **adapters:** scan Cline across editor hosts and add Roo ([#203](https://github.com/samzong/Recall/issues/203))
* **adapters:** index Kiro CLI v2/v3 session files ([#204](https://github.com/samzong/Recall/issues/204))
* **adapters:** index VS Code Chat sessions and CLI usage ([#205](https://github.com/samzong/Recall/issues/205))
* **adapters:** index Goose sessions.db ([#206](https://github.com/samzong/Recall/issues/206))
* **adapters:** index Cline CLI sessions on the cline source ([#207](https://github.com/samzong/Recall/issues/207))


### Fixes

* **rx:** support dsh reasoning effort controls ([#191](https://github.com/samzong/Recall/issues/191))


### Documentation

* **readme:** refresh project visuals ([#193](https://github.com/samzong/Recall/issues/193))
* **rx:** add hosting guide for embedders ([#194](https://github.com/samzong/Recall/issues/194))
* **adapters:** add ZCode to the support table ([#202](https://github.com/samzong/Recall/issues/202))
* **adapters:** add Goose to the architecture diagram ([#208](https://github.com/samzong/Recall/issues/208))


## [0.5.7](https://github.com/samzong/Recall/compare/v0.5.6...v0.5.7) (2026-08-28)


### Fixes

* **rx:** scope hosted harness env and harden dsh profile install ([#188](https://github.com/samzong/Recall/issues/188))


### Documentation

* **rx:** add launcher design contract and agent rules ([#189](https://github.com/samzong/Recall/issues/189))


## [0.5.6](https://github.com/samzong/Recall/compare/v0.5.5...v0.5.6) (2026-08-28)


### Features

* **rx:** add hosted gateway launch path ([#187](https://github.com/samzong/Recall/issues/187))


## [0.5.5](https://github.com/samzong/Recall/compare/v0.5.4...v0.5.5) (2026-08-28)


### Features

* **adapters:** open Copilot desktop sessions via ghapp ([#183](https://github.com/samzong/Recall/issues/183))
* **rx:** add Kimi Code launch path ([#185](https://github.com/samzong/Recall/issues/185))
* **rx:** launch harnesses from picker letter shortcuts ([#186](https://github.com/samzong/Recall/issues/186))


### Fixes

* **rx:** stabilize dsh installation ([#184](https://github.com/samzong/Recall/issues/184))


## [0.5.4](https://github.com/samzong/Recall/compare/v0.5.3...v0.5.4) (2026-08-27)


### Features

* **rx:** add max-permission launch defaults ([#175](https://github.com/samzong/Recall/issues/175))
* **rx:** add shell completions ([#177](https://github.com/samzong/Recall/issues/177))
* **mcp:** serve a read-only session index over stdio ([#178](https://github.com/samzong/Recall/issues/178))
* **recall:** add wrapped usage stats card ([#179](https://github.com/samzong/Recall/issues/179))
* **rx:** add 'none' provider to skip provider injection ([#180](https://github.com/samzong/Recall/issues/180))


### Fixes

* **rx:** include provider name on catalog fetch errors ([#169](https://github.com/samzong/Recall/issues/169))
* **rx:** exit successfully on update help
* **rx:** honor OpenCode long-form model flags
* **rx:** reject non-object Pi models.json roots ([#171](https://github.com/samzong/Recall/issues/171))
* **rx:** ignore option detectors after -- ([#172](https://github.com/samzong/Recall/issues/172))
* **rx:** persist update checks and serialize state writes ([#173](https://github.com/samzong/Recall/issues/173))
* **rx:** preserve non-UTF-8 arguments and executable paths ([#174](https://github.com/samzong/Recall/issues/174))
* **mcp:** preserve existing host registration ([#182](https://github.com/samzong/Recall/issues/182))


### Documentation

* **rx:** refresh architecture diagram ([#176](https://github.com/samzong/Recall/issues/176))


## [0.5.3](https://github.com/samzong/Recall/compare/v0.5.2...v0.5.3) (2026-08-24)


### Features

* **rx:** add provider model catalogs ([#165](https://github.com/samzong/Recall/issues/165))
* **rx:** add DeepSeek Harness support ([#166](https://github.com/samzong/Recall/issues/166))
* **search:** improve multi-term relevance ([#167](https://github.com/samzong/Recall/issues/167))
* **powercontext:** add recall backfill extension ([#168](https://github.com/samzong/Recall/issues/168))


## [0.5.2](https://github.com/samzong/Recall/compare/v0.5.1...v0.5.2) (2026-08-24)


### Features

* **rx:** add provider management ([#162](https://github.com/samzong/Recall/issues/162))


### Fixes

* **rx:** reconcile seeded catalog ownership ([#163](https://github.com/samzong/Recall/issues/163))
* **tui:** preserve contrast in light terminals ([#164](https://github.com/samzong/Recall/issues/164))


## [0.5.1](https://github.com/samzong/Recall/compare/v0.5.0...v0.5.1) (2026-08-23)


### Features

* **adapters:** add kimi-code source adapter ([#141](https://github.com/samzong/Recall/issues/141))
* **rx:** add rx gateway launcher for agent harnesses ([#146](https://github.com/samzong/Recall/issues/146))
* **rx:** install missing harnesses and seed Claude catalogs ([#147](https://github.com/samzong/Recall/issues/147))
* **rx:** allow named gateway profiles over shared drivers ([#148](https://github.com/samzong/Recall/issues/148))


### Fixes

* **sync:** skip command envelopes when deriving session titles ([#142](https://github.com/samzong/Recall/issues/142))
* **rx:** harden profile keys and release dry runs ([#149](https://github.com/samzong/Recall/issues/149))
* **rx:** align version identity and serialize catalog seeds ([#150](https://github.com/samzong/Recall/issues/150))


### Refactors

* **db:** derive scope message totals from session counts ([#144](https://github.com/samzong/Recall/issues/144))


### Documentation

* **trace:** add recall trace CLI design proposal ([#143](https://github.com/samzong/Recall/issues/143))


## [0.5.0](https://github.com/samzong/Recall/compare/v0.4.0...v0.5.0) (2026-08-14)


### Features

* **adapters:** add DeepSeek Harness support ([#129](https://github.com/samzong/Recall/issues/129))


### Fixes

* **deps:** close known RustSec vulnerabilities ([#130](https://github.com/samzong/Recall/issues/130))
* **release:** gate builds on validated tags ([#131](https://github.com/samzong/Recall/issues/131))
* **config:** fail closed on invalid settings ([#132](https://github.com/samzong/Recall/issues/132))
* **sync:** honor excluded transcript paths ([#133](https://github.com/samzong/Recall/issues/133))
* **export:** read JSONL from one snapshot ([#134](https://github.com/samzong/Recall/issues/134))
* **export:** replace JSONL targets atomically ([#135](https://github.com/samzong/Recall/issues/135))
* **share:** prevent deploying unmanaged directory contents ([#136](https://github.com/samzong/Recall/issues/136))
* **cli:** reject invalid time filters ([#137](https://github.com/samzong/Recall/issues/137))
* **search:** bound semantic pagination ([#138](https://github.com/samzong/Recall/issues/138))
* **info:** read indexed source stats ([#139](https://github.com/samzong/Recall/issues/139))
* **tui:** move usage refresh off event loop ([#140](https://github.com/samzong/Recall/issues/140))


### Documentation

* **changelog:** back-fill history and the 0.4.0 upgrade note ([#126](https://github.com/samzong/Recall/issues/126))


### revert

* **release:** put version choice back in the maintainer's hands ([#128](https://github.com/samzong/Recall/issues/128))

## [0.4.0](https://github.com/samzong/Recall/compare/v0.3.0...v0.4.0) (2026-08-11)


### ⚠ BREAKING CHANGES

* **scope:** unify project scope across CLI, TUI, and sync ([#118](https://github.com/samzong/Recall/issues/118))

Upgrading from 0.3.x: commands that take a session set — `recall search`,
`recall session list`, `recall export`, `recall sync` — no longer cover every
project by default. Inside a Git checkout they resolve to that project,
including its other worktrees; pass `--project all` for the previous global
behaviour. `--repo` is deprecated in favour of `--project`, which now also
accepts `owner/repo` and remote URLs. `protocol_version` is `2`: extensions and
scripts relying on the flagless global scope must be updated. The TUI setting
`default_current_repo_scope` is removed; the TUI follows the same automatic
scope as the CLI.

### Features

* **bench:** add CodSpeed performance benchmarks ([#117](https://github.com/samzong/Recall/issues/117)) ([29bbdde](https://github.com/samzong/Recall/commit/29bbdde0dee589c7a3dc0940ae478d75b4cd21ad))
* **reflect:** add broader reflection signals ([#108](https://github.com/samzong/Recall/issues/108)) ([de6db94](https://github.com/samzong/Recall/commit/de6db943b05e61d92648e024150a1731403d4e63))
* **reflect:** add scope kind to reports ([19b6474](https://github.com/samzong/Recall/commit/19b647400c94474271bc2f60603fe2f3f29dfd50))
* **reflect:** support personal scope resolution ([4a7a561](https://github.com/samzong/Recall/commit/4a7a561fa55e3f903afade3f80deff809d6e7b37))
* **scope:** unify project scope across CLI, TUI, and sync ([#118](https://github.com/samzong/Recall/issues/118)) ([fc764f9](https://github.com/samzong/Recall/commit/fc764f933a7ad0be293797c65b385cee04504e28))
* **session:** index portable session topology ([#115](https://github.com/samzong/Recall/issues/115)) ([1493329](https://github.com/samzong/Recall/commit/149332962bd197a3f472c2bc4071a2a9e1ef424a))
* **tui:** navigate subagents and show session lineage ([#116](https://github.com/samzong/Recall/issues/116)) ([e0111cd](https://github.com/samzong/Recall/commit/e0111cd47028c65e5606be07a638453d636b90ce))


### Fixes

* **bench:** measure steady state, and pin the measurement environment ([#119](https://github.com/samzong/Recall/issues/119)) ([8925d5b](https://github.com/samzong/Recall/commit/8925d5b84918504516c181d06d169324da0d5bd5))
* **clipboard:** fall back wl-copy -&gt; xclip -&gt; xsel on Linux ([#111](https://github.com/samzong/Recall/issues/111)) ([6b2f21f](https://github.com/samzong/Recall/commit/6b2f21ff544fc8a7a6ab8babe1d2b87482dca975))
* **reflect:** align personal scope polish ([6e6d33c](https://github.com/samzong/Recall/commit/6e6d33c3e6511ac85021b73091852e0eb3341e59))
* **release:** scope release-please to the root package and pre-1.0 bumps ([#125](https://github.com/samzong/Recall/issues/125)) ([42172b0](https://github.com/samzong/Recall/commit/42172b02dcd7149b61faef2161be34056acfa94d))
* **utils:** satisfy workspace clippy ([5ee941f](https://github.com/samzong/Recall/commit/5ee941f09e75854526a16c41f41bd1810edd77ff))


### Performance

* **cursor:** stop rebuilding global metadata once per session ([#121](https://github.com/samzong/Recall/issues/121)) ([396b036](https://github.com/samzong/Recall/commit/396b03636c0da8db8a4d270dc5b541c2bdedbac2))
* **sync:** account for what each adapter actually costs ([#120](https://github.com/samzong/Recall/issues/120)) ([0570dde](https://github.com/samzong/Recall/commit/0570ddeff7e175b7c513e8f09e97829cdce93a41))


### Refactors

* **adapters:** extract shared json and path helpers ([#103](https://github.com/samzong/Recall/issues/103)) ([f295faf](https://github.com/samzong/Recall/commit/f295fafcc2fcbf269e19f4dbd8818984794ad01e))
* **adapters:** extract shared session_state_is_current helper ([#105](https://github.com/samzong/Recall/issues/105)) ([8293fca](https://github.com/samzong/Recall/commit/8293fca2b85a28a532c6adfac33dc98bc9606c0c))
* **adapters:** extract shared usage helpers ([#104](https://github.com/samzong/Recall/issues/104)) ([35c8917](https://github.com/samzong/Recall/commit/35c89172b994d91176cf3cf95e9bca3c05bb5600))
* **sync:** extract SyncJob for session sync orchestration ([#106](https://github.com/samzong/Recall/issues/106)) ([6714f61](https://github.com/samzong/Recall/commit/6714f61c86f7268f1c65aa253ce3bbe1738c7dfd))
* **tui:** centralize UI colors in Theme tokens ([#114](https://github.com/samzong/Recall/issues/114)) ([22625bf](https://github.com/samzong/Recall/commit/22625bf8979a185d9913c1bfb20290ac466d492b))
* **tui:** consolidate picker state and cursor helpers ([#102](https://github.com/samzong/Recall/issues/102)) ([cdbe356](https://github.com/samzong/Recall/commit/cdbe3568776c89685e0e83b4890d78e9e0ef57b7))


### Documentation

* **agents:** add module-level guidance files ([#101](https://github.com/samzong/Recall/issues/101)) ([44debb4](https://github.com/samzong/Recall/commit/44debb41c73767ad18c6a0ea8928297adc6e9092))
* **reflect:** clarify phased scope roadmap ([9ed0f68](https://github.com/samzong/Recall/commit/9ed0f689a647bab7ce9c2b5666fea131dcadc036))
* **reflect:** convert design to KEP format ([ebd38f1](https://github.com/samzong/Recall/commit/ebd38f196e21eaf0af2988057125f5c47c851548))

## [0.3.0](https://github.com/samzong/Recall/compare/v0.2.10...v0.3.0) (2026-07-08)


### Features

* Seed viewing search from list query ([#80](https://github.com/samzong/Recall/issues/80))
* Add core protocol outputs ([#85](https://github.com/samzong/Recall/issues/85))
* Add cli list and external dispatch ([#89](https://github.com/samzong/Recall/issues/89))
* Add official extension release flow ([#92](https://github.com/samzong/Recall/issues/92))
* Manage official extensions ([#94](https://github.com/samzong/Recall/issues/94))
* Add jsonl include projection ([#97](https://github.com/samzong/Recall/issues/97))
* Add extension recall-reflect ([#83](https://github.com/samzong/Recall/issues/83))


### Fixes

* Skip semantic worker in debug builds ([#84](https://github.com/samzong/Recall/issues/84))
* Make session refresh atomic ([#88](https://github.com/samzong/Recall/issues/88))
* Keep extension releases out of latest ([#93](https://github.com/samzong/Recall/issues/93))
* Fill selected result row highlight ([#91](https://github.com/samzong/Recall/issues/91))
* Support page scrolling in session panes ([#90](https://github.com/samzong/Recall/issues/90))
* Capture scrollbar drag ([#96](https://github.com/samzong/Recall/issues/96))
* Set release repo context ([#99](https://github.com/samzong/Recall/issues/99))


### Refactors

* Slim pub surface and split large modules ([#81](https://github.com/samzong/Recall/issues/81))
* Simplify extension metadata ([#95](https://github.com/samzong/Recall/issues/95))


### Documentation

* Add agent guidance and align development docs ([#82](https://github.com/samzong/Recall/issues/82))


## [0.2.10](https://github.com/samzong/Recall/compare/v0.2.9...v0.2.10) (2026-07-06)


### Features

* Add scroll anchoring, mouse selection, and scrollbars ([#78](https://github.com/samzong/Recall/issues/78))


### Fixes

* Keep selected session visible ([#68](https://github.com/samzong/Recall/issues/68))
* Clarify shortcut hints for search and detail views ([#71](https://github.com/samzong/Recall/issues/71))


## [0.2.9](https://github.com/samzong/Recall/compare/v0.2.8...v0.2.9) (2026-07-06)


### Features

* Overhaul session page renderer with markdown and editorial layout ([#56](https://github.com/samzong/Recall/issues/56))
* Add repo identity scope for list, search, and export ([#59](https://github.com/samzong/Recall/issues/59))
* Add agent handoff flow ([#58](https://github.com/samzong/Recall/issues/58))
* Install bundled agent skill ([#60](https://github.com/samzong/Recall/issues/60))
* Default sessions to current repo scope ([#61](https://github.com/samzong/Recall/issues/61))


### Fixes

* Purge orphan grok usage events on migrate ([#64](https://github.com/samzong/Recall/issues/64))
* Exclude subagent sessions from indexing ([#63](https://github.com/samzong/Recall/issues/63))
* Parse token usage from session updates ([#65](https://github.com/samzong/Recall/issues/65))


### Documentation

* Add share link intent routing to recall skill ([#57](https://github.com/samzong/Recall/issues/57))
* Refine recall skill project lookup
* Add chinese readme with language switch ([#66](https://github.com/samzong/Recall/issues/66))


## [0.2.8](https://github.com/samzong/Recall/compare/v0.2.7...v0.2.8) (2026-06-16)


### Features

* Add CLI session workflows ([#51](https://github.com/samzong/Recall/issues/51))
* Add session preview rendering ([#53](https://github.com/samzong/Recall/issues/53))
* Add shell completions ([#54](https://github.com/samzong/Recall/issues/54))
* Move search to background worker with deferred filters ([#55](https://github.com/samzong/Recall/issues/55))


### Fixes

* Use wrangler project domain for share URLs ([#50](https://github.com/samzong/Recall/issues/50))


### Refactors

* Split session command modules ([#52](https://github.com/samzong/Recall/issues/52))


## [0.2.7](https://github.com/samzong/Recall/compare/v0.2.6...v0.2.7) (2026-06-11)


### Features

* Publish sessions to Cloudflare Pages ([#49](https://github.com/samzong/Recall/issues/49))


### Fixes

* Restore agent transcript project attribution ([#47](https://github.com/samzong/Recall/issues/47))
* Default to latest active sessions ([#48](https://github.com/samzong/Recall/issues/48))


## [0.2.6](https://github.com/samzong/Recall/compare/v0.2.5...v0.2.6) (2026-06-10)


### Features

* Show session detail summary ([#42](https://github.com/samzong/Recall/issues/42))
* Add JSONL import ([#43](https://github.com/samzong/Recall/issues/43))


### Fixes

* Improve export help ([#45](https://github.com/samzong/Recall/issues/45))


### Documentation

* Add recall project memory skill ([#41](https://github.com/samzong/Recall/issues/41))
* Update export usage ([#46](https://github.com/samzong/Recall/issues/46))


## [0.2.5](https://github.com/samzong/Recall/compare/v0.2.4...v0.2.5) (2026-06-05)


### Features

* Add Recall website ([#36](https://github.com/samzong/Recall/issues/36))
* Opt-out sessions from indexing via excluded_paths globs ([#38](https://github.com/samzong/Recall/issues/38))


### Fixes

* Bump openssl, rustls-webpki, rand for CVE remediation ([#35](https://github.com/samzong/Recall/issues/35))
* Durable cwd fallback + parse custom-title, summary, duration ([#37](https://github.com/samzong/Recall/issues/37))
* Dedupe adjacent duplicate assistant messages ([#40](https://github.com/samzong/Recall/issues/40))


### Documentation

* Expand repo description to reflect current feature scope


## [0.2.4](https://github.com/samzong/Recall/compare/v0.2.2...v0.2.4) (2026-05-30)


### Features

* Add project directory filter ([#27](https://github.com/samzong/Recall/issues/27))
* Add machine-readable session export ([#28](https://github.com/samzong/Recall/issues/28))
* Index session events ([#30](https://github.com/samzong/Recall/issues/30))
* Open Codex sessions in app ([#32](https://github.com/samzong/Recall/issues/32))


## [0.2.2](https://github.com/samzong/Recall/compare/v0.2.1...v0.2.2) (2026-05-25)


### Features

* Add homebrew tap update workflow
* Add Pi usage support ([#25](https://github.com/samzong/Recall/issues/25))


### Documentation

* Update README.md


## [0.2.1](https://github.com/samzong/Recall/compare/v0.2.0...v0.2.1) (2026-05-24)


### Features

* Add OpenCode token usage ([#22](https://github.com/samzong/Recall/issues/22))
* Add usage dashboard ([#23](https://github.com/samzong/Recall/issues/23))


### Fixes

* Improve usage CLI filtering and display ([#21](https://github.com/samzong/Recall/issues/21))


## [0.2.0](https://github.com/samzong/Recall/compare/v0.1.6...v0.2.0) (2026-05-22)


### Features

* Add efficient filter controls ([#17](https://github.com/samzong/Recall/issues/17))
* Add Cline adapter ([#18](https://github.com/samzong/Recall/issues/18))
* Unify filter controls ([#19](https://github.com/samzong/Recall/issues/19))


### Documentation

* Update support matrix for Cline


## [0.1.6](https://github.com/samzong/Recall/compare/v0.1.5...v0.1.6) (2026-05-20)


### Features

* Add search eval harness and tune hybrid retrieval ([#11](https://github.com/samzong/Recall/issues/11))
* Add Cursor IDE adapter ([#15](https://github.com/samzong/Recall/issues/15))
* Enable resume command using --resume flag
* Add Antigravity CLI source ([#16](https://github.com/samzong/Recall/issues/16))


### Documentation

* Add positioning intro and TUI capability rows
* Add architecture diagram to README


## [0.1.5](https://github.com/samzong/Recall/compare/v0.1.4...v0.1.5) (2026-04-13)


### Performance

* Make OpenCode sync incremental and restore safe scans ([#7](https://github.com/samzong/Recall/issues/7))
* Make sync incremental via shared file_scan helper ([#8](https://github.com/samzong/Recall/issues/8))
* Make sync incremental via shared file_scan helper ([#10](https://github.com/samzong/Recall/issues/10))


### Refactors

* Make metal default on macos via target-specific deps ([#6](https://github.com/samzong/Recall/issues/6))


## [0.1.4](https://github.com/samzong/Recall/compare/v0.1.3...v0.1.4) (2026-04-11)


### ⚠ BREAKING CHANGES

* Merge index into sync with --force flag


## [0.1.3](https://github.com/samzong/Recall/compare/v0.1.2...v0.1.3) (2026-04-11)


### Features

* Add Gemini CLI and Kiro CLI adapters ([#2](https://github.com/samzong/Recall/issues/2))
* Add GitHub Copilot CLI adapter ([#4](https://github.com/samzong/Recall/issues/4))


### Performance

* Enable metal on macOS, fix tokenizer/batch overhead ([#5](https://github.com/samzong/Recall/issues/5))


## [0.1.1](https://github.com/samzong/Recall/compare/v0.1.0...v0.1.1) (2026-04-09)


### Features

* Add persistent settings and semantic queue


### Refactors

* Replace in-process semantic worker with background subprocess


## [0.1.0](https://github.com/samzong/Recall/releases/tag/v0.1.0) (2026-04-09)
