use std::fmt::Write as _;
mod paths;
use paths::*;
mod bundle;
pub(crate) use bundle::{render_bundle_html, render_bundle_html_with_active};
mod timeline;
use timeline::*;
mod content;
use content::*;

use std::collections::{BTreeMap, HashMap, HashSet};

use anyhow::{Result, bail};
use pulldown_cmark::{CodeBlockKind, CowStr, Event, Options, Parser, Tag, TagEnd, html};

use crate::session::related::RelatedRelation;
use crate::types::{EvidenceVisibility, Message, Role, Session, SessionEventRecord};
use crate::utils;

use super::assets::{
    CHEVRON_SVG, MERMAID_ENHANCE_SCRIPT, MERMAID_MARKER, SESSION_PAGE_CSS, SESSION_PAGE_SCRIPT,
};
use super::meta::SessionDisplayMeta;

pub(crate) const MAX_BUNDLE_SESSIONS: usize = 64;
const STRUCTURED_EVENT_LIMIT: usize = 256;
const STRUCTURED_FIELD_CHAR_LIMIT: usize = 240;
const STRUCTURED_SUMMARY_CHAR_LIMIT: usize = 240;
const STRUCTURED_TEXT_CHAR_LIMIT: usize = 32_000;

#[derive(Debug, Clone, Default)]
pub(crate) struct ShareRenderOptions {
    pub(crate) tldr_markdown: Option<String>,
    pub(crate) allow_secrets: bool,
}

#[derive(Debug, Clone)]
pub(crate) struct BundledSessionInput {
    pub(crate) session: Session,
    pub(crate) messages: Vec<Message>,
    pub(crate) events: Vec<SessionEventRecord>,
    pub(crate) display_meta: SessionDisplayMeta,
    pub(crate) parent_id: Option<String>,
    pub(crate) depth: usize,
    pub(crate) relation: Option<RelatedRelation>,
    pub(crate) via: Option<String>,
    pub(crate) role_label: Option<String>,
    pub(crate) display_title: String,
    pub(crate) spawn_anchor: Option<u32>,
}

struct SpawnCard {
    panel_id: String,
    badge: String,
    title: String,
    meta: String,
}

pub(crate) fn share_id_for_session(session: &Session) -> String {
    let candidate =
        if session.source_id.trim().is_empty() { &session.id } else { &session.source_id };
    let mut out = String::with_capacity(candidate.len());
    for c in candidate.chars() {
        if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
            out.push(c);
        } else if !out.ends_with('-') {
            out.push('-');
        }
    }
    let trimmed = out.trim_matches('-').to_string();
    if trimmed.is_empty() { session.id.clone() } else { trimmed }
}
#[cfg(any(test, feature = "bench"))]
pub(crate) fn render_session_html(
    session: &Session,
    messages: &[Message],
    events: &[SessionEventRecord],
    display_meta: &SessionDisplayMeta,
) -> String {
    render_session_html_inner(session, messages, events, display_meta, None, true)
}

pub(crate) fn render_session_preview_html(
    session: &Session,
    messages: &[Message],
    events: &[SessionEventRecord],
    display_meta: &SessionDisplayMeta,
) -> String {
    render_session_html_inner(session, messages, events, display_meta, None, false)
}

#[cfg(test)]
pub(crate) fn render_session_html_with_tldr(
    session: &Session,
    messages: &[Message],
    events: &[SessionEventRecord],
    display_meta: &SessionDisplayMeta,
    tldr_markdown: Option<&str>,
) -> String {
    render_session_html_inner(session, messages, events, display_meta, tldr_markdown, true)
}

fn render_session_html_inner(
    session: &Session,
    messages: &[Message],
    events: &[SessionEventRecord],
    display_meta: &SessionDisplayMeta,
    tldr_markdown: Option<&str>,
    load_external_fonts: bool,
) -> String {
    let sanitizer = PathSanitizer::for_session(session);
    let empty_spawns = BTreeMap::new();
    let title = session.custom_title.as_deref().unwrap_or(&session.title);
    let display_title = display_title(&sanitizer.sanitize(title));
    let blocks = prepare_render_blocks(
        messages,
        events,
        session.source == "claude-code",
        &sanitizer,
        &empty_spawns,
    );
    let user_toc = collect_user_toc(&blocks);
    let mut out = String::new();
    out.push_str("<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">");
    out.push_str("<meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">");
    out.push_str("<meta name=\"robots\" content=\"noindex,nofollow\">");
    out.push_str("<meta name=\"referrer\" content=\"no-referrer\">");
    out.push_str("<link rel=\"icon\" href=\"data:,\">");
    if load_external_fonts {
        out.push_str("<link rel=\"preconnect\" href=\"https://fonts.googleapis.com\">");
        out.push_str("<link rel=\"preconnect\" href=\"https://fonts.gstatic.com\" crossorigin>");
        out.push_str("<link rel=\"stylesheet\" href=\"https://fonts.googleapis.com/css2?family=Newsreader:opsz,wght@6..72,400;6..72,500;6..72,600&family=JetBrains+Mono:wght@400;500&display=swap\">");
    }
    out.push_str("<title>");
    out.push_str(&escape_html(&display_title));
    out.push_str("</title><style>");
    out.push_str(SESSION_PAGE_CSS);
    out.push_str("</style></head><body>");
    out.push_str("<header class=\"site-header\"><div class=\"site-header-inner\"><h1>");
    out.push_str(&escape_html(&display_title));
    out.push_str("</h1><div class=\"meta\"><span class=\"meta-item\">");
    out.push_str(&escape_html(&format_source_label(&session.source)));
    out.push_str("</span><span class=\"meta-sep\"></span><span class=\"meta-item\">");
    out.push_str(&escape_html(&format_started_at(session.started_at)));
    out.push_str("</span><span class=\"meta-sep\"></span><span class=\"meta-item\">");
    out.push_str(&messages.len().to_string());
    out.push_str(" messages</span>");
    append_header_display_meta(&mut out, display_meta);
    out.push_str("<button type=\"button\" class=\"details-toggle\" aria-expanded=\"false\" hidden>Expand all</button>");
    out.push_str("</div></div></header>");
    out.push_str("<div class=\"layout\"><div class=\"page\"><article class=\"document\">");
    if let Some(tldr) = tldr_markdown.filter(|tldr| !tldr.trim().is_empty()) {
        render_tldr_html(&mut out, tldr, &sanitizer);
    }
    if blocks.is_empty() {
        out.push_str("<p class=\"empty\">No messages in this session.</p>");
    } else {
        let mut user_index = 0usize;
        for block in blocks {
            if matches!(&block, RenderBlock::User(_, _)) {
                user_index += 1;
                render_block_html(&mut out, block, Some(user_index), None, &sanitizer);
            } else {
                render_block_html(&mut out, block, None, None, &sanitizer);
            }
        }
    }
    out.push_str("</article></div>");
    render_user_toc(&mut out, &user_toc);
    out.push_str("</div>");
    out.push_str("<footer class=\"site-footer\"><div class=\"site-footer-inner\">");
    out.push_str("<span class=\"brand-dot\"></span><span>Published with <b>Recall</b></span>");
    out.push_str("</div></footer>");
    out.push_str(SESSION_PAGE_SCRIPT);
    if out.contains(MERMAID_MARKER) {
        out.push_str(MERMAID_ENHANCE_SCRIPT);
    }
    out.push_str("</body></html>");
    out
}
fn render_tldr_html(out: &mut String, markdown: &str, sanitizer: &PathSanitizer) {
    out.push_str("<section class=\"tldr\" aria-labelledby=\"tldr-title\">");
    out.push_str("<h2 id=\"tldr-title\" class=\"tldr-title\">TL;DR</h2>");
    render_content(out, markdown, false, sanitizer);
    out.push_str("</section>");
}

fn collect_user_toc(blocks: &[RenderBlock<'_>]) -> Vec<(usize, String)> {
    let mut entries = Vec::new();
    let mut index = 0usize;
    for block in blocks {
        let RenderBlock::User(content, _) = block else {
            continue;
        };
        index += 1;
        entries.push((index, user_toc_label(content)));
    }
    entries
}

fn render_user_toc(out: &mut String, entries: &[(usize, String)]) {
    if entries.is_empty() {
        return;
    }
    out.push_str(
        "<aside class=\"user-toc\" aria-label=\"Questions in this conversation\"><p class=\"user-toc-title\">Questions</p>",
    );
    out.push_str(
        "<button type=\"button\" class=\"toc-nav-btn toc-up\" aria-label=\"Previous question\"><svg viewBox=\"0 0 16 16\" fill=\"none\" aria-hidden=\"true\"><path d=\"M4 10l4-4 4 4\" stroke=\"currentColor\" stroke-width=\"1.6\" stroke-linecap=\"round\" stroke-linejoin=\"round\"/></svg></button>",
    );
    out.push_str("<nav class=\"toc-ticks\">");
    for (index, label) in entries {
        out.push_str("<a class=\"tick\" href=\"#user-");
        out.push_str(&index.to_string());
        out.push_str("\"><span class=\"tick-label\"><span class=\"tick-n\">");
        let _formatted = write!(out, "{index:02}");
        out.push_str("</span><span class=\"tick-t\">");
        out.push_str(&escape_html(label));
        out.push_str("</span></span><span class=\"tick-line\"></span></a>");
    }
    out.push_str("</nav>");
    out.push_str(
        "<button type=\"button\" class=\"toc-nav-btn toc-down\" aria-label=\"Next question\"><svg viewBox=\"0 0 16 16\" fill=\"none\" aria-hidden=\"true\"><path d=\"M4 6l4 4 4-4\" stroke=\"currentColor\" stroke-width=\"1.6\" stroke-linecap=\"round\" stroke-linejoin=\"round\"/></svg></button>",
    );
    out.push_str("</aside>");
}

fn render_bundle_user_toc(
    out: &mut String,
    entries: &[(usize, String)],
    panel_id: &str,
    active: bool,
) {
    out.push_str("<aside class=\"user-toc");
    if active {
        out.push_str(" is-active");
    }
    out.push_str("\" data-toc-for=\"");
    out.push_str(panel_id);
    out.push_str("\" aria-label=\"Questions in this conversation\"");
    if entries.is_empty() {
        out.push_str(" hidden");
    }
    out.push_str("><p class=\"user-toc-title\">Questions</p>");
    out.push_str(
        "<button type=\"button\" class=\"toc-nav-btn toc-up\" aria-label=\"Previous question\"><svg viewBox=\"0 0 16 16\" fill=\"none\" aria-hidden=\"true\"><path d=\"M4 10l4-4 4 4\" stroke=\"currentColor\" stroke-width=\"1.6\" stroke-linecap=\"round\" stroke-linejoin=\"round\"/></svg></button>",
    );
    out.push_str("<nav class=\"toc-ticks\">");
    for (index, label) in entries {
        out.push_str("<a class=\"tick\" href=\"#");
        out.push_str(panel_id);
        out.push_str("-user-");
        out.push_str(&index.to_string());
        out.push_str("\"><span class=\"tick-label\"><span class=\"tick-n\">");
        let _formatted = write!(out, "{index:02}");
        out.push_str("</span><span class=\"tick-t\">");
        out.push_str(&escape_html(label));
        out.push_str("</span></span><span class=\"tick-line\"></span></a>");
    }
    out.push_str("</nav>");
    out.push_str(
        "<button type=\"button\" class=\"toc-nav-btn toc-down\" aria-label=\"Next question\"><svg viewBox=\"0 0 16 16\" fill=\"none\" aria-hidden=\"true\"><path d=\"M4 6l4 4 4-4\" stroke=\"currentColor\" stroke-width=\"1.6\" stroke-linecap=\"round\" stroke-linejoin=\"round\"/></svg></button>",
    );
    out.push_str("</aside>");
}

fn render_block_html(
    out: &mut String,
    block: RenderBlock<'_>,
    user_index: Option<usize>,
    panel_id: Option<&str>,
    sanitizer: &PathSanitizer,
) {
    match block {
        RenderBlock::User(content, spawn_cards) => {
            let index = user_index.unwrap_or(1);
            out.push_str("<section class=\"turn user\" id=\"");
            if let Some(pid) = panel_id {
                out.push_str(pid);
                out.push_str("-user-");
            } else {
                out.push_str("user-");
            }
            out.push_str(&index.to_string());
            out.push_str("\"><span class=\"role-label\">User</span><div class=\"user-block\">");
            render_content(out, &content, false, sanitizer);
            out.push_str("</div>");
            if let Some(cards) = spawn_cards {
                render_spawn_cards(out, cards);
            }
            out.push_str("</section>");
        }
        RenderBlock::Assistant(segments) => {
            out.push_str(
                "<section class=\"turn assistant\"><span class=\"role-label\">Assistant</span><div class=\"assistant-body\">",
            );
            for segment in segments {
                match segment {
                    AssistantSegment::Text { content, suppress_legacy_logs } => {
                        render_content(out, &content, suppress_legacy_logs, sanitizer);
                    }
                    AssistantSegment::LegacyTools(logs) => {
                        out.push_str("<div class=\"tool-run\">");
                        render_tool_group(out, &logs, |out, log| {
                            render_log_segment(out, log, sanitizer);
                        });
                        out.push_str("</div>");
                    }
                    AssistantSegment::StructuredTools { executions, truncated } => {
                        out.push_str("<div class=\"tool-run\">");
                        render_tool_group(out, &executions, render_structured_execution);
                        if truncated {
                            out.push_str(
                                "<p class=\"tool-timeline-note\">Tool timeline truncated.</p>",
                            );
                        }
                        out.push_str("</div>");
                    }
                    AssistantSegment::SpawnCards(cards) => {
                        render_spawn_cards(out, cards);
                    }
                }
            }
            out.push_str("</div></section>");
        }
    }
}

fn render_spawn_cards(out: &mut String, cards: &[SpawnCard]) {
    for card in cards {
        out.push_str("<a class=\"spawn-card\" href=\"?s=");
        out.push_str(&card.panel_id);
        out.push_str("\" data-panel-target=\"");
        out.push_str(&card.panel_id);
        out.push_str("\"><span class=\"spawn-card-badge\">");
        out.push_str(&escape_html(&card.badge));
        out.push_str("</span><span class=\"spawn-card-title\">");
        out.push_str(&escape_html(&card.title));
        out.push_str("</span><span class=\"spawn-card-meta\">");
        out.push_str(&escape_html(&card.meta));
        out.push_str("</span></a>");
    }
}

fn append_header_display_meta(out: &mut String, display_meta: &SessionDisplayMeta) {
    if display_meta.models.is_empty() && display_meta.thinking_depths.is_empty() {
        return;
    }
    out.push_str("<span class=\"meta-tags\">");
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
fn display_title(title: &str) -> String {
    truncate_display_text(&strip_simple_markdown(title.lines().next().unwrap_or(title).trim()), 100)
}

fn user_toc_label(content: &str) -> String {
    let line =
        content.lines().map(str::trim).find(|line| !line.is_empty()).unwrap_or("User message");
    let clean = strip_simple_markdown(line);
    if clean.is_empty() { "User message".to_string() } else { truncate_display_text(&clean, 52) }
}

fn strip_simple_markdown(text: &str) -> String {
    text.replace("**", "").replace('`', "")
}

fn truncate_display_text(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max_chars.saturating_sub(1)).collect();
    out.push('…');
    out
}

fn format_source_label(source: &str) -> String {
    let mut chars = source.chars();
    let Some(first) = chars.next() else {
        return String::new();
    };
    let mut out = String::new();
    out.extend(first.to_uppercase());
    out.extend(chars);
    out
}
fn format_started_at(started_at: i64) -> String {
    jiff::Timestamp::from_millisecond(started_at).ok().map_or_else(
        || "unknown time".to_string(),
        |dt| {
            dt.to_zoned_datetime(jiff::tz::TimeZone::system())
                .strftime("%Y-%m-%d %H:%M")
                .to_string()
        },
    )
}

fn escape_html(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for c in input.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests;
