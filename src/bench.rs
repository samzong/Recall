use std::path::{Path, PathBuf};
use std::time::Instant;

use anyhow::Result;
use serde::Deserialize;

use crate::db::search::{SearchEngine, SearchFilters, TimeRange};
use crate::db::store::Store;
use crate::project_scope::ProjectScope;
use crate::types::SearchResult;

const EVAL_TOP_K_MAX: usize = 20;

pub(crate) fn run_search(query: &str) -> Result<()> {
    println!("=== Recall Search Cold-Path Benchmark ===\n");
    println!("  query: {query}\n");

    let t_open = Instant::now();
    let store = Store::open()?;
    let open_ms = t_open.elapsed().as_millis();

    let engine = SearchEngine::new(&store.conn);
    let filters = SearchFilters {
        sources: None,
        time_range: TimeRange::All,
        scope: ProjectScope::Global,
        thread_role: None,
        excluded_session_id: None,
    };

    let t_search = Instant::now();
    let results = engine.search(query, &filters, 20)?;
    let search_ms = t_search.elapsed().as_millis();

    let total_ms = open_ms + search_ms;

    println!("  {:<18}{:>10}  {:>7}", "step", "ms", "%");
    println!("  {:<18}{:>10}  {:>7}", "----", "--", "-");
    let row = |name: &str, ms: u128| {
        let pct = if total_ms > 0 { (ms as f64) * 100.0 / total_ms as f64 } else { 0.0 };
        println!("  {name:<18}{ms:>10}  {pct:>6.1}%");
    };
    row("store open", open_ms);
    row("search", search_ms);
    println!("  {:<18}{:>10}", "total", total_ms);
    println!("\n  ({} results)\n", results.len());

    Ok(())
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct ExpectedSession {
    pub(crate) source: String,
    pub(crate) source_id: String,
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct EvalEntry {
    pub(crate) query: String,
    pub(crate) expected: Vec<ExpectedSession>,
    #[serde(default)]
    #[allow(dead_code)] // optional metadata in eval dataset JSON
    pub(crate) notes: Option<String>,
}

#[derive(Debug, Clone)]
pub(crate) struct EvalFailure {
    pub(crate) query: String,
    pub(crate) rank: Option<usize>,
    pub(crate) expected: Vec<ExpectedSession>,
}

#[derive(Debug, Clone)]
pub(crate) struct ResultSummary {
    pub(crate) rank: usize,
    pub(crate) source: String,
    pub(crate) source_id: String,
    pub(crate) title: String,
    pub(crate) is_expected: bool,
}

#[derive(Debug, Clone)]
pub(crate) struct QueryDetail {
    pub(crate) query: String,
    pub(crate) total_expected: usize,
    pub(crate) hits_in_top_k: usize,
    pub(crate) best_rank: Option<usize>,
    pub(crate) top_results: Vec<ResultSummary>,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct EvalReport {
    pub(crate) total: usize,
    pub(crate) hit_at_5: usize,
    pub(crate) hit_at_10: usize,
    pub(crate) mrr_sum: f64,
    pub(crate) failures: Vec<EvalFailure>,
    pub(crate) details: Vec<QueryDetail>,
}

impl EvalReport {
    pub(crate) fn mrr(&self) -> f64 {
        if self.total == 0 { 0.0 } else { self.mrr_sum / self.total as f64 }
    }

    pub(crate) fn hit_at_5_pct(&self) -> f64 {
        pct(self.hit_at_5, self.total)
    }

    pub(crate) fn hit_at_10_pct(&self) -> f64 {
        pct(self.hit_at_10, self.total)
    }
}

fn pct(num: usize, denom: usize) -> f64 {
    if denom == 0 { 0.0 } else { (num as f64) * 100.0 / denom as f64 }
}

pub(crate) fn evaluate(
    engine: &SearchEngine,
    entries: &[EvalEntry],
    top_k_max: usize,
) -> Result<EvalReport> {
    let filters = SearchFilters {
        sources: None,
        time_range: TimeRange::All,
        scope: ProjectScope::Global,
        thread_role: None,
        excluded_session_id: None,
    };
    let mut report = EvalReport { total: entries.len(), ..Default::default() };

    for entry in entries {
        let results = engine.search(&entry.query, &filters, top_k_max)?;
        let best_rank = find_best_rank(&results, &entry.expected);
        let hits_in_top_k = count_expected_hits(&results, &entry.expected);

        report.details.push(QueryDetail {
            query: entry.query.clone(),
            total_expected: entry.expected.len(),
            hits_in_top_k,
            best_rank,
            top_results: build_result_summaries(&results, &entry.expected, 10),
        });

        match best_rank {
            Some(rank) => {
                if rank <= 5 {
                    report.hit_at_5 += 1;
                }
                if rank <= 10 {
                    report.hit_at_10 += 1;
                }
                report.mrr_sum += 1.0 / rank as f64;
                if rank > 5 {
                    report.failures.push(EvalFailure {
                        query: entry.query.clone(),
                        rank: Some(rank),
                        expected: entry.expected.clone(),
                    });
                }
            }
            None => {
                report.failures.push(EvalFailure {
                    query: entry.query.clone(),
                    rank: None,
                    expected: entry.expected.clone(),
                });
            }
        }
    }

    Ok(report)
}

fn find_best_rank(results: &[SearchResult], expected: &[ExpectedSession]) -> Option<usize> {
    for (i, result) in results.iter().enumerate() {
        if is_expected(result, expected) {
            return Some(i + 1);
        }
    }
    None
}

fn count_expected_hits(results: &[SearchResult], expected: &[ExpectedSession]) -> usize {
    results.iter().filter(|r| is_expected(r, expected)).count()
}

fn is_expected(result: &SearchResult, expected: &[ExpectedSession]) -> bool {
    expected
        .iter()
        .any(|e| e.source == result.session.source && e.source_id == result.session.source_id)
}

fn build_result_summaries(
    results: &[SearchResult],
    expected: &[ExpectedSession],
    limit: usize,
) -> Vec<ResultSummary> {
    results
        .iter()
        .take(limit)
        .enumerate()
        .map(|(i, r)| ResultSummary {
            rank: i + 1,
            source: r.session.source.clone(),
            source_id: r.session.source_id.clone(),
            title: r.session.title.clone(),
            is_expected: is_expected(r, expected),
        })
        .collect()
}

pub(crate) fn run_eval(dataset_override: Option<&str>, verbose: bool) -> Result<()> {
    let dataset_path = resolve_dataset_path(dataset_override)?;
    let entries = load_dataset(&dataset_path)?;

    if entries.is_empty() {
        println!("No entries in dataset: {}", dataset_path.display());
        return Ok(());
    }

    let store = Store::open()?;
    let engine = SearchEngine::new(&store.conn);

    println!("Search Evaluation");
    println!("  dataset : {}", dataset_path.display());
    println!("  mode    : fts");
    println!("  entries : {}", entries.len());
    println!();

    let report = evaluate(&engine, &entries, EVAL_TOP_K_MAX)?;
    print_report(&report, EVAL_TOP_K_MAX, verbose);

    Ok(())
}

fn print_report(report: &EvalReport, top_k_max: usize, verbose: bool) {
    if verbose {
        print_per_query_details(report, top_k_max);
    }

    println!("Metrics");
    println!("  Hit@5   {}/{} ({:.1}%)", report.hit_at_5, report.total, report.hit_at_5_pct());
    println!("  Hit@10  {}/{} ({:.1}%)", report.hit_at_10, report.total, report.hit_at_10_pct());
    println!("  MRR     {:.3}", report.mrr());
    println!();

    if verbose || report.failures.is_empty() {
        return;
    }

    println!("Failures (rank > 5 or not in top-{top_k_max})");
    for failure in &report.failures {
        let rank_label = match failure.rank {
            Some(r) => format!("rank {r:<3}"),
            None => "miss    ".to_string(),
        };
        println!("  [{rank_label}] {}", failure.query);
        for expected in &failure.expected {
            println!("             expected {}/{}", expected.source, expected.source_id);
        }
    }
}

fn print_per_query_details(report: &EvalReport, top_k_max: usize) {
    for (idx, detail) in report.details.iter().enumerate() {
        let rank_label = match detail.best_rank {
            Some(r) => format!("rank {r}/{top_k_max}"),
            None => "MISS".to_string(),
        };
        println!("[{}/{}] {}", idx + 1, report.total, detail.query);
        println!(
            "  {} | {}/{} expected in top-{}",
            rank_label, detail.hits_in_top_k, detail.total_expected, top_k_max
        );
        println!("  top-{}:", detail.top_results.len());
        for r in &detail.top_results {
            let marker = if r.is_expected { '*' } else { ' ' };
            let title_short = shorten_title(&r.title, 70);
            println!(
                "    {rank:>2}. {marker} {src}/{sid}",
                rank = r.rank,
                marker = marker,
                src = r.source,
                sid = r.source_id,
            );
            println!("         {title_short}");
        }
        println!();
    }
}

fn shorten_title(title: &str, max_chars: usize) -> String {
    let flat: String =
        title.chars().map(|c| if c.is_whitespace() || c.is_control() { ' ' } else { c }).collect();
    let normalized: String = flat.split_whitespace().collect::<Vec<_>>().join(" ");
    if normalized.chars().count() <= max_chars {
        normalized
    } else {
        let head: String = normalized.chars().take(max_chars.saturating_sub(3)).collect();
        format!("{head}...")
    }
}

fn resolve_dataset_path(override_path: Option<&str>) -> Result<PathBuf> {
    if let Some(p) = override_path {
        return Ok(PathBuf::from(p));
    }
    let data_dir = dirs::data_dir()
        .ok_or_else(|| anyhow::anyhow!("cannot determine data directory"))?
        .join("recall");
    Ok(data_dir.join("search-eval.json"))
}

fn load_dataset(path: &Path) -> Result<Vec<EvalEntry>> {
    if !path.exists() {
        anyhow::bail!(
            "dataset not found: {}\nCreate one from search-eval.example.json or pass --dataset <PATH>.",
            path.display()
        );
    }
    let raw = std::fs::read_to_string(path)?;
    let entries: Vec<EvalEntry> = serde_json::from_str(&raw)?;
    Ok(entries)
}

pub(crate) fn dump_sessions() -> Result<()> {
    let store = Store::open()?;
    let mut stmt = store.conn.prepare(
        "SELECT source, source_id, started_at, title FROM sessions ORDER BY started_at DESC",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, i64>(2)?,
            row.get::<_, String>(3)?,
        ))
    })?;

    for row in rows {
        let (source, source_id, started_at, title) = row?;
        let ts = chrono::DateTime::from_timestamp_millis(started_at)
            .map(|dt| dt.format("%Y-%m-%dT%H:%M:%S").to_string())
            .unwrap_or_else(|| "-".to_string());
        let flat_title = flatten_for_tsv(&title);
        println!("{source}\t{source_id}\t{ts}\t{flat_title}");
    }

    Ok(())
}

fn flatten_for_tsv(s: &str) -> String {
    let replaced: String =
        s.chars().map(|c| if c.is_whitespace() || c.is_control() { ' ' } else { c }).collect();
    replaced.split_whitespace().collect::<Vec<_>>().join(" ")
}
