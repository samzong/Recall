use recall::bench_api::{
    BenchStore, IndexWorkload, McpGetSessionWorkload, RenderWorkload, SearchIndex, SyncWorkload,
    Transcript, UsageWorkload, normalize_remote_url,
};

fn checked<T>(result: anyhow::Result<T>) -> T {
    result.unwrap_or_else(|error| {
        eprintln!("Benchmark failed: {error:#}");
        std::process::exit(1)
    })
}

fn main() {
    divan::main();
}

fn warm_up<T, F: Fn() -> T>(work: &F) {
    divan::black_box(work());
}

/// Turning raw agent transcripts into sessions, messages, usage and events.
mod parsing {
    use super::*;

    /// Turn counts spanning a short session up to a long working session.
    const TURNS: &[u32] = &[8, 64, 256];

    #[divan::bench(args = TURNS)]
    fn claude_code(bencher: divan::Bencher, turns: u32) {
        let transcript = checked(Transcript::claude(turns));
        let parse = || divan::black_box(checked(transcript.parse_claude(true)));
        warm_up(&parse);
        bencher.bench(parse);
    }

    /// Same transcript without the tool-call event stream, the path taken when
    /// only search and usage data is refreshed.
    #[divan::bench]
    fn claude_code_messages_only(bencher: divan::Bencher) {
        let transcript = checked(Transcript::claude(64));
        let parse = || divan::black_box(checked(transcript.parse_claude(false)));
        warm_up(&parse);
        bencher.bench(parse);
    }

    #[divan::bench(args = TURNS)]
    fn codex(bencher: divan::Bencher, turns: u32) {
        let transcript = checked(Transcript::codex(turns));
        let parse = || divan::black_box(checked(transcript.parse_codex(true)));
        warm_up(&parse);
        bencher.bench(parse);
    }
}

/// Writing sessions into SQLite, including FTS5 index maintenance.
mod indexing {
    use super::*;

    /// The measured store is generated per iteration, so the warm-up needs its
    /// own throwaway store rather than the one being measured.
    fn warm_up_persist(workload: &IndexWorkload) {
        let store = checked(BenchStore::empty());
        divan::black_box(checked(workload.persist(&store)));
    }

    #[divan::bench(args = [8, 64])]
    fn persist_sessions(bencher: divan::Bencher, sessions: u32) {
        let workload = IndexWorkload::generate(sessions, 24);
        warm_up_persist(&workload);
        bencher
            .with_inputs(|| checked(BenchStore::empty()))
            .bench_local_refs(|store| divan::black_box(checked(workload.persist(store))));
    }

    /// One long session: message insert throughput rather than session upserts.
    #[divan::bench]
    fn persist_long_session(bencher: divan::Bencher) {
        let workload = IndexWorkload::generate(1, 512);
        warm_up_persist(&workload);
        bencher
            .with_inputs(|| checked(BenchStore::empty()))
            .bench_local_refs(|store| divan::black_box(checked(workload.persist(store))));
    }
}

mod incremental_sync_unchanged {
    use super::*;

    #[divan::bench]
    fn messages_64_events_16_usage_16(bencher: divan::Bencher) {
        divan::black_box(checked(
            SyncWorkload::incremental_sync_unchanged().and_then(SyncWorkload::run),
        ));
        bencher
            .with_inputs(|| checked(SyncWorkload::incremental_sync_unchanged()))
            .bench_local_values(|workload| divan::black_box(checked(workload.run())));
    }
}

mod refresh_existing_session {
    use super::*;

    #[divan::bench]
    fn messages_64_events_16_usage_16(bencher: divan::Bencher) {
        divan::black_box(checked(
            SyncWorkload::refresh_existing_session().and_then(SyncWorkload::run),
        ));
        bencher
            .with_inputs(|| checked(SyncWorkload::refresh_existing_session()))
            .bench_local_values(|workload| divan::black_box(checked(workload.run())));
    }
}

mod mcp_get_session {
    use super::*;

    fn bench(bencher: divan::Bencher, build: fn() -> anyhow::Result<McpGetSessionWorkload>) {
        let workload = checked(build());
        let get = || checked(workload.run());
        warm_up(&get);
        bencher.bench_local(get);
    }

    #[divan::bench]
    fn short_full_8_messages(bencher: divan::Bencher) {
        bench(bencher, McpGetSessionWorkload::short_full_8);
    }

    #[divan::bench]
    fn medium_full_32_messages(bencher: divan::Bencher) {
        bench(bencher, McpGetSessionWorkload::medium_full_32);
    }

    #[divan::bench]
    fn long_head_response_cap_256_messages(bencher: divan::Bencher) {
        bench(bencher, McpGetSessionWorkload::long_head_response_cap_256);
    }

    #[divan::bench]
    fn long_tail_response_cap_256_messages(bencher: divan::Bencher) {
        bench(bencher, McpGetSessionWorkload::long_tail_response_cap_256);
    }
}

mod search {
    use super::*;

    #[divan::bench]
    fn keyword_single_term(bencher: divan::Bencher) {
        let index = checked(SearchIndex::build(64, 24));
        let search = || divan::black_box(checked(index.keyword_search("sqlite")));
        warm_up(&search);
        bencher.bench_local(search);
    }

    #[divan::bench]
    fn keyword_multi_term(bencher: divan::Bencher) {
        let index = checked(SearchIndex::build(64, 24));
        let search = || divan::black_box(checked(index.keyword_search("sqlite query index")));
        warm_up(&search);
        bencher.bench_local(search);
    }

    #[divan::bench]
    fn export_jsonl(bencher: divan::Bencher) {
        let index = checked(SearchIndex::build(32, 24));
        let export = || divan::black_box(checked(index.export_jsonl()));
        warm_up(&export);
        bencher.bench_local(export);
    }
}

mod analytics {
    use super::*;

    #[divan::bench(args = [1_000, 10_000])]
    fn aggregate_usage(bencher: divan::Bencher, events: u32) {
        let workload = UsageWorkload::generate(events);
        let aggregate = || divan::black_box(workload.aggregate());
        warm_up(&aggregate);
        bencher.bench(aggregate);
    }

    const MICRO_BATCH: usize = 4_096;

    #[divan::bench(args = [MICRO_BATCH])]
    fn remote_url_normalization(bencher: divan::Bencher, batch: usize) {
        let normalize = || {
            let mut matched = 0;
            for _ in 0..batch {
                matched +=
                    normalize_remote_url(divan::black_box("git@github.com:samzong/Recall.git"))
                        .map_or(0, |slug| slug.len());
            }
            divan::black_box(matched)
        };
        warm_up(&normalize);
        bencher.bench(normalize);
    }
}

/// Rendering a session for the CLI and for the shareable HTML page.
mod rendering {
    use super::*;

    #[divan::bench(args = [32, 256])]
    fn plain_transcript(bencher: divan::Bencher, messages: u32) {
        let workload = RenderWorkload::generate(messages);
        let render = || divan::black_box(workload.render_plain());
        warm_up(&render);
        bencher.bench(render);
    }

    #[divan::bench(args = [32, 256])]
    fn share_html(bencher: divan::Bencher, messages: u32) {
        let workload = RenderWorkload::generate(messages);
        let render = || divan::black_box(workload.render_html());
        warm_up(&render);
        bencher.bench(render);
    }
}
