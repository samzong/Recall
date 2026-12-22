use super::{FileHistoryCoverage, FileHistorySourceCoverage, SearchEngine};

impl SearchEngine<'_> {
    pub(super) fn file_history_coverage(
        &self,
        sources: Option<&[String]>,
    ) -> anyhow::Result<FileHistoryCoverage> {
        let selected = |source: &str| {
            sources.is_none_or(|sources| sources.iter().any(|selected| selected == source))
        };
        let mut coverage = std::collections::BTreeMap::new();
        let adapters = crate::adapters::all_adapters();
        for adapter in &adapters {
            if sources.is_some() && selected(adapter.id()) {
                coverage.insert(
                    adapter.id().to_string(),
                    FileHistorySourceCoverage {
                        source: adapter.id().to_string(),
                        registered: true,
                        supports_event_backfill: crate::adapters::source_supports_event_backfill(
                            adapter.id(),
                        ),
                        ..Default::default()
                    },
                );
            }
        }
        let mut stmt = self.conn.prepare("SELECT s.source, COUNT(*), SUM(s.is_import), SUM(p.session_id IS NULL) FROM sessions s LEFT JOIN event_session_state p ON p.session_id = s.id GROUP BY s.source")?;
        for row in stmt.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, u64>(1)?,
                row.get::<_, u64>(2)?,
                row.get::<_, u64>(3)?,
            ))
        })? {
            let (source, indexed_sessions, imported_sessions, sessions_without_parser_state) = row?;
            if !selected(&source) {
                continue;
            }
            let entry =
                coverage.entry(source.clone()).or_insert_with(|| FileHistorySourceCoverage {
                    registered: adapters.iter().any(|adapter| adapter.id() == source),
                    supports_event_backfill: crate::adapters::source_supports_event_backfill(
                        &source,
                    ),
                    source,
                    ..Default::default()
                });
            entry.indexed_sessions = indexed_sessions;
            entry.imported_sessions = imported_sessions;
            entry.sessions_without_parser_state = sessions_without_parser_state;
        }
        let mut stmt = self.conn.prepare("SELECT source, parser_version, COUNT(*) FROM event_session_state GROUP BY source, parser_version")?;
        for row in stmt.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, u32>(1)?, row.get::<_, u64>(2)?))
        })? {
            let (source, version, count) = row?;
            if let Some(entry) = coverage.get_mut(&source) {
                entry.observed_parser_versions.insert(version, count);
            }
        }
        Ok(FileHistoryCoverage {
            scope: "selected_sources_all_indexed_sessions".to_string(),
            native_source_scan: "not_performed".to_string(),
            parser_currency: "recorded_versions_only".to_string(),
            import_coverage: "unknown".to_string(),
            sources: coverage.into_values().collect(),
        })
    }
}
