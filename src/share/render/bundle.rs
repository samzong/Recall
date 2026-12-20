use super::*;

pub(crate) fn render_bundle_html(
    sessions: &[BundledSessionInput],
    tldr_markdown: Option<&str>,
    load_external_fonts: bool,
) -> Result<String> {
    render_bundle_html_with_active(sessions, tldr_markdown, load_external_fonts, None)
}

pub(crate) fn render_bundle_html_with_active(
    sessions: &[BundledSessionInput],
    tldr_markdown: Option<&str>,
    load_external_fonts: bool,
    active_session_id: Option<&str>,
) -> Result<String> {
    if sessions.is_empty() {
        bail!("cannot render an empty session bundle");
    }
    if sessions.len() > MAX_BUNDLE_SESSIONS {
        bail!(
            "session bundle has {} sessions, which exceeds the {MAX_BUNDLE_SESSIONS} session limit",
            sessions.len()
        );
    }
    if sessions.len() == 1 {
        let only = &sessions[0];
        return Ok(render_session_html_inner(
            &only.session,
            &only.messages,
            &only.events,
            &only.display_meta,
            tldr_markdown,
            load_external_fonts,
        ));
    }

    let mut panel_ids = Vec::with_capacity(sessions.len());
    let mut id_to_index = HashMap::with_capacity(sessions.len());
    for (idx, item) in sessions.iter().enumerate() {
        let panel_id = if idx == 0 { "root".to_string() } else { format!("s{idx}") };
        panel_ids.push(panel_id);
        id_to_index.insert(item.session.id.as_str(), idx);
    }

    let mut spawn_cards_by_parent: Vec<BTreeMap<u32, Vec<SpawnCard>>> =
        (0..sessions.len()).map(|_| BTreeMap::new()).collect();
    for (idx, item) in sessions.iter().enumerate() {
        if idx == 0 {
            continue;
        }
        let Some(parent_id) = item.parent_id.as_deref() else {
            continue;
        };
        let Some(&parent_idx) = id_to_index.get(parent_id) else {
            continue;
        };
        let Some(anchor_seq) = item.spawn_anchor else {
            continue;
        };
        let badge = item
            .role_label
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .map(std::string::ToString::to_string)
            .or_else(|| item.relation.map(|r| r.as_str().to_string()))
            .unwrap_or_else(|| "related".to_string());
        spawn_cards_by_parent[parent_idx].entry(anchor_seq).or_default().push(SpawnCard {
            panel_id: panel_ids[idx].clone(),
            badge,
            title: display_title(
                &PathSanitizer::for_session(&item.session).sanitize(&item.display_title),
            ),
            meta: format!(
                "{} · {} msgs",
                bundle_source_label(&item.session.source),
                item.messages.len()
            ),
        });
    }

    let active_idx = active_session_id
        .and_then(|id| sessions.iter().position(|item| item.session.id == id))
        .unwrap_or(0);
    let primary = &sessions[0];
    let primary_title = display_title(
        &PathSanitizer::for_session(&primary.session).sanitize(&primary.display_title),
    );
    let active_item = &sessions[active_idx];
    let active_title = display_title(
        &PathSanitizer::for_session(&active_item.session).sanitize(&active_item.display_title),
    );
    let bundle_sessions_meta = sessions
        .iter()
        .map(|s| format!("{}:{}", s.session.source, s.session.source_id))
        .collect::<Vec<_>>()
        .join(",");
    let bundle_summary_label = format_bundle_header_summary(sessions);
    let active_panel_meta = format_panel_meta(&active_item.session, active_item.messages.len());

    let mut out = String::new();
    out.push_str("<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">");
    out.push_str("<meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">");
    out.push_str("<meta name=\"robots\" content=\"noindex,nofollow\">");
    out.push_str("<meta name=\"referrer\" content=\"no-referrer\">");
    out.push_str("<meta name=\"recall-session-count\" content=\"");
    out.push_str(&sessions.len().to_string());
    out.push_str("\"><meta name=\"recall-bundle-sessions\" content=\"");
    out.push_str(&escape_html(&bundle_sessions_meta));
    out.push_str("\"><link rel=\"icon\" href=\"data:,\">");
    if load_external_fonts {
        out.push_str("<link rel=\"preconnect\" href=\"https://fonts.googleapis.com\">");
        out.push_str("<link rel=\"preconnect\" href=\"https://fonts.gstatic.com\" crossorigin>");
        out.push_str("<link rel=\"stylesheet\" href=\"https://fonts.googleapis.com/css2?family=Newsreader:opsz,wght@6..72,400;6..72,500;6..72,600&family=JetBrains+Mono:wght@400;500&display=swap\">");
    }
    out.push_str("<title>");
    out.push_str(&escape_html(&primary_title));
    out.push_str("</title><style>");
    out.push_str(SESSION_PAGE_CSS);
    out.push_str("</style></head><body class=\"has-tree\">");

    out.push_str("<header class=\"site-header\"><div class=\"site-header-inner\"><h1>");
    out.push_str(&escape_html(&primary_title));
    out.push_str("</h1><div class=\"meta\"><span class=\"meta-item\">");
    out.push_str(&escape_html(&bundle_summary_label));
    out.push_str("</span><span class=\"meta-sep\"></span><span class=\"meta-item\" data-active-session-label>");
    out.push_str(&escape_html(&active_panel_meta));
    out.push_str("</span>");
    append_bundle_header_tags(&mut out, &active_item.display_meta);
    out.push_str("<button type=\"button\" class=\"details-toggle\" aria-expanded=\"false\" hidden>Expand all</button>");
    out.push_str("</div></div></header>");

    let mut tree_nav_html = String::new();
    for (idx, item) in sessions.iter().enumerate() {
        let panel_id = &panel_ids[idx];
        let title =
            display_title(&PathSanitizer::for_session(&item.session).sanitize(&item.display_title));
        let badge = tree_item_badge(idx, item);
        tree_nav_html.push_str("<a class=\"tree-item");
        if idx == active_idx {
            tree_nav_html.push_str(" is-active");
        }
        tree_nav_html.push_str("\" href=\"?s=");
        tree_nav_html.push_str(panel_id);
        tree_nav_html.push_str("\" data-panel-target=\"");
        tree_nav_html.push_str(panel_id);
        tree_nav_html.push_str("\" style=\"--tree-depth:");
        tree_nav_html.push_str(&item.depth.to_string());
        tree_nav_html.push_str("\"><span class=\"tree-item-title\">");
        tree_nav_html.push_str(&escape_html(&title));
        tree_nav_html.push_str("</span><span class=\"tree-item-meta\">");
        tree_nav_html.push_str(&escape_html(&badge));
        tree_nav_html.push_str(" · ");
        tree_nav_html.push_str(&item.messages.len().to_string());
        tree_nav_html.push_str(" msgs</span></a>");
    }

    out.push_str("<div class=\"layout has-tree\">");
    out.push_str("<details class=\"mobile-tree-switcher\"><summary class=\"mobile-tree-summary\"><span class=\"mobile-tree-label\">Sessions (");
    out.push_str(&sessions.len().to_string());
    out.push_str(")</span><span class=\"mobile-tree-current\" data-active-tree-title>");
    out.push_str(&escape_html(&active_title));
    out.push_str(
        "</span></summary><nav class=\"session-tree-nav\" aria-label=\"Sessions in this bundle\">",
    );
    out.push_str(&tree_nav_html);
    out.push_str("</nav></details>");

    out.push_str("<aside class=\"session-tree\" aria-label=\"Sessions in this bundle\"><p class=\"session-tree-title\">Sessions (");
    out.push_str(&sessions.len().to_string());
    out.push_str(")</p><nav class=\"session-tree-nav\">");
    out.push_str(&tree_nav_html);
    out.push_str("</nav></aside>");

    out.push_str("<div class=\"page\">");
    let mut panel_tocs: Vec<(String, Vec<(usize, String)>)> = Vec::with_capacity(sessions.len());
    for (idx, item) in sessions.iter().enumerate() {
        let panel_id = &panel_ids[idx];
        let sanitizer = PathSanitizer::for_session(&item.session);
        let title =
            display_title(&PathSanitizer::for_session(&item.session).sanitize(&item.display_title));
        let panel_meta = format_panel_meta(&item.session, item.messages.len());
        let models_attr = item.display_meta.models.join(", ");
        let thinking_attr = item.display_meta.thinking_depths.join(", ");

        let trimmed = trim_fork_prefix(item, sessions, &id_to_index, &panel_ids);
        let blocks = prepare_render_blocks(
            trimmed.messages,
            &trimmed.events,
            item.session.source == "claude-code",
            &sanitizer,
            &spawn_cards_by_parent[idx],
        );
        let user_toc = collect_user_toc(&blocks);

        out.push_str("<section class=\"session-panel");
        if idx == active_idx {
            out.push_str(" is-active");
        }
        out.push_str("\" id=\"panel-");
        out.push_str(panel_id);
        out.push_str("\" data-panel-id=\"");
        out.push_str(panel_id);
        out.push_str("\" data-panel-title=\"");
        out.push_str(&escape_html(&title));
        out.push_str("\" data-panel-meta=\"");
        out.push_str(&escape_html(&panel_meta));
        out.push_str("\" data-panel-models=\"");
        out.push_str(&escape_html(&models_attr));
        out.push_str("\" data-panel-thinking=\"");
        out.push_str(&escape_html(&thinking_attr));
        out.push_str("\">");

        out.push_str("<div class=\"panel-heading\"><h2 class=\"panel-title\">");
        out.push_str(&escape_html(&title));
        out.push_str("</h2><p class=\"panel-subtitle\">");
        out.push_str(&escape_html(&panel_meta));
        out.push_str("</p></div>");

        out.push_str("<article class=\"document\">");
        if idx == 0
            && let Some(tldr) = tldr_markdown.filter(|tldr| !tldr.trim().is_empty())
        {
            render_tldr_html(&mut out, tldr, &sanitizer);
        }
        if let Some((parent_panel, parent_title, inherited_count)) = trimmed.fork_banner {
            out.push_str("<div class=\"fork-banner\">Inherited first ");
            out.push_str(&inherited_count.to_string());
            out.push_str(" messages from <a href=\"?s=");
            out.push_str(&parent_panel);
            out.push_str("\" data-panel-target=\"");
            out.push_str(&parent_panel);
            out.push_str("\">");
            out.push_str(&escape_html(&parent_title));
            out.push_str("</a></div>");
        }
        if blocks.is_empty() {
            out.push_str("<p class=\"empty\">No messages in this session.</p>");
        } else {
            let mut user_index = 0usize;
            for block in blocks {
                if matches!(&block, RenderBlock::User(_, _)) {
                    user_index += 1;
                    render_block_html(
                        &mut out,
                        block,
                        Some(user_index),
                        Some(panel_id),
                        &sanitizer,
                    );
                } else {
                    render_block_html(&mut out, block, None, Some(panel_id), &sanitizer);
                }
            }
        }
        out.push_str("</article></section>");
        panel_tocs.push((panel_id.clone(), user_toc));
    }
    out.push_str("</div>");

    for (idx, (panel_id, toc)) in panel_tocs.iter().enumerate() {
        render_bundle_user_toc(&mut out, toc, panel_id, idx == active_idx);
    }
    out.push_str("</div>");
    out.push_str("<footer class=\"site-footer\"><div class=\"site-footer-inner\">");
    out.push_str("<span class=\"brand-dot\"></span><span>Published with <b>Recall</b></span>");
    out.push_str("</div></footer>");
    out.push_str(SESSION_PAGE_SCRIPT);
    if out.contains(MERMAID_MARKER) {
        out.push_str(MERMAID_ENHANCE_SCRIPT);
    }
    out.push_str("</body></html>");
    Ok(out)
}

pub(super) struct TrimmedSession<'a> {
    messages: &'a [Message],
    events: Vec<SessionEventRecord>,
    fork_banner: Option<(String, String, usize)>,
}

pub(super) fn trim_fork_prefix<'a>(
    item: &'a BundledSessionInput,
    sessions: &'a [BundledSessionInput],
    id_to_index: &HashMap<&str, usize>,
    panel_ids: &[String],
) -> TrimmedSession<'a> {
    if item.relation != Some(RelatedRelation::Fork) {
        return TrimmedSession {
            messages: &item.messages,
            events: item.events.clone(),
            fork_banner: None,
        };
    }
    let Some(parent_id) = item.parent_id.as_deref() else {
        return TrimmedSession {
            messages: &item.messages,
            events: item.events.clone(),
            fork_banner: None,
        };
    };
    let Some(&parent_idx) = id_to_index.get(parent_id) else {
        return TrimmedSession {
            messages: &item.messages,
            events: item.events.clone(),
            fork_banner: None,
        };
    };
    let parent = &sessions[parent_idx];
    let k = item
        .messages
        .iter()
        .zip(parent.messages.iter())
        .take_while(|(c, p)| c.role == p.role && c.content == p.content)
        .count();
    if k == 0 {
        return TrimmedSession {
            messages: &item.messages,
            events: item.events.clone(),
            fork_banner: None,
        };
    }
    let slice = &item.messages[k..];
    let cutoff_seq = slice.first().map(|m| m.seq);
    let filtered_events = item
        .events
        .iter()
        .filter(|ev| match (ev.message_seq, cutoff_seq) {
            (Some(seq), Some(cutoff)) => seq >= cutoff,
            (Some(_), None) => false,
            (None, _) => true,
        })
        .cloned()
        .collect();
    let banner = Some((
        panel_ids[parent_idx].clone(),
        display_title(&PathSanitizer::for_session(&parent.session).sanitize(&parent.display_title)),
        k,
    ));
    TrimmedSession { messages: slice, events: filtered_events, fork_banner: banner }
}

pub(super) fn format_bundle_header_summary(sessions: &[BundledSessionInput]) -> String {
    let mut unique_sources: Vec<String> = Vec::new();
    for item in sessions {
        let label = bundle_source_label(&item.session.source);
        if !unique_sources.iter().any(|existing| existing == &label) {
            unique_sources.push(label);
        }
    }
    format!("{} · {} sessions", unique_sources.join(" + "), sessions.len())
}

pub(super) fn bundle_source_label(source: &str) -> String {
    match source {
        "claude-code" => "Claude".to_string(),
        "codex" => "Codex".to_string(),
        "cursor" => "Cursor".to_string(),
        "grok" => "Grok".to_string(),
        "antigravity-cli" | "antigravity" => "Antigravity".to_string(),
        "copilot-cli" => "Copilot".to_string(),
        "kimi-code" => "Kimi".to_string(),
        "opencode" => "OpenCode".to_string(),
        "rx-agent" => "rx-agent".to_string(),
        "devin" => "Devin".to_string(),
        other => format_source_label(other),
    }
}

pub(super) fn format_panel_meta(session: &Session, msg_count: usize) -> String {
    format!(
        "{} · {} · {} messages",
        bundle_source_label(&session.source),
        format_started_at(session.started_at),
        msg_count
    )
}

pub(super) fn tree_item_badge(idx: usize, item: &BundledSessionInput) -> String {
    if idx == 0 {
        return format!("root · {}", bundle_source_label(&item.session.source));
    }
    if item.via.as_deref() == Some("confer") {
        if let Some(role) = item.role_label.as_deref().filter(|s| !s.trim().is_empty()) {
            return format!("confer · {role}");
        }
        return "confer".to_string();
    }
    match item.relation {
        Some(rel) => format!("{} · {}", rel.as_str(), bundle_source_label(&item.session.source)),
        None => bundle_source_label(&item.session.source),
    }
}

pub(super) fn append_bundle_header_tags(out: &mut String, display_meta: &SessionDisplayMeta) {
    let empty = display_meta.models.is_empty() && display_meta.thinking_depths.is_empty();
    out.push_str("<span class=\"meta-tags\" data-active-meta-tags");
    if empty {
        out.push_str(" hidden");
    }
    out.push('>');
    if !display_meta.models.is_empty() {
        out.push_str("<span class=\"meta-tag\">model <b>");
        out.push_str(&escape_html(&display_meta.models.join(", ")));
        out.push_str("</b></span>");
    }
    if !display_meta.thinking_depths.is_empty() {
        out.push_str("<span class=\"meta-tag\">thinking <b>");
        out.push_str(&escape_html(&display_meta.thinking_depths.join(", ")));
        out.push_str("</b></span>");
    }
    out.push_str("</span>");
}
