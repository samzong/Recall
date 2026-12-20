use super::*;
use crate::config::AppConfig;
use crate::db::store::Store;
use crate::types::{SearchResult, Session};
use ratatui::{Terminal, backend::TestBackend};

#[test]
fn result_list_preserves_age_suffix_for_long_cjk_titles() {
    let store = Store::open_in_memory().unwrap();
    let mut app = App::new(
        &store,
        vec![("antigravity".to_string(), "Antigravity".to_string())],
        AppConfig::default(),
    );
    let started_at = jiff::Timestamp::now().as_millisecond() - 26 * 3600 * 1000;
    let long_cjk =
        "这是一个非常长的中文提示词用于复现会话列表右侧时间被截断的问题\n第二行".repeat(2);
    app.results = vec![
        SearchResult {
            session: Session {
                id: "s1".to_string(),
                source: "antigravity".to_string(),
                source_id: "src1".to_string(),
                title: long_cjk.clone(),
                directory: None,
                repo_remote: None,
                repo_slug: None,
                repo_name: None,
                started_at,
                updated_at: None,
                message_count: 1,
                entrypoint: None,
                custom_title: None,
                summary: None,
                duration_minutes: None,
                source_file_path: None,
                is_import: false,
                locations: Vec::new(),
                alternative_versions: 0,
            },
            snippet: None,
        },
        SearchResult {
            session: Session {
                id: "s2".to_string(),
                source: "antigravity".to_string(),
                source_id: "src2".to_string(),
                title: long_cjk,
                directory: None,
                repo_remote: None,
                repo_slug: None,
                repo_name: None,
                started_at,
                updated_at: None,
                message_count: 1,
                entrypoint: None,
                custom_title: None,
                summary: None,
                duration_minutes: None,
                source_file_path: None,
                is_import: false,
                locations: vec![crate::host::Location {
                    host: crate::host::Host {
                        id: "host-1".to_string(),
                        name: "macbook-workstation-dev".to_string(),
                        revision: 1,
                    },
                    directory: None,
                    source_file_path: None,
                    observed_at: 0,
                }],
                alternative_versions: 2,
            },
            snippet: None,
        },
    ];

    for width in [80u16, 120, 160] {
        let mut terminal = Terminal::new(TestBackend::new(width, 12)).unwrap();
        terminal.draw(|f| render_search(f, &app, &mut Vec::new())).unwrap();
        let area = terminal.backend().buffer().area;
        let list_inner = search_layout(area).list_inner();
        for row_offset in 0..2u16 {
            let row: String = (list_inner.x..list_inner.right())
                .map(|x| terminal.backend().buffer()[(x, list_inner.y + row_offset)].symbol())
                .collect();
            assert!(
                row.trim_end().ends_with("  1d"),
                "width {width} row {row_offset} clipped age suffix in row: {row:?}"
            );
        }
    }
}
