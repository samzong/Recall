use super::*;

pub(super) fn render_content(
    out: &mut String,
    text: &str,
    suppress_legacy_logs: bool,
    sanitizer: &PathSanitizer,
) {
    out.push_str("<div class=\"prose\">");
    let mut prose = String::new();
    let mut pending_logs = Vec::new();
    let mut rendered = false;

    let flush_logs = |out: &mut String, pending: &mut Vec<String>| {
        if pending.is_empty() {
            return;
        }
        render_tool_group(out, pending, |out, log| render_log_segment(out, log, sanitizer));
        pending.clear();
    };

    let lines: Vec<&str> = text.lines().collect();
    let mut index = 0usize;
    while index < lines.len() {
        let sanitized = utils::sanitize_line(lines[index]);
        if is_oai_mem_citation_start(&sanitized) {
            if !prose.trim().is_empty() {
                render_markdown_text(out, &prose);
                prose.clear();
            }
            let (citation, next_index) = collect_oai_mem_citation(&lines, index);
            pending_logs.push(sanitizer.sanitize(&citation));
            rendered = true;
            index = next_index;
            continue;
        }
        if is_log_line(&sanitized) {
            if !prose.trim().is_empty() {
                render_markdown_text(out, &prose);
                prose.clear();
            }
            if suppress_legacy_logs {
                rendered = true;
            } else {
                pending_logs.push(sanitizer.sanitize(&sanitized));
                rendered = true;
            }
        } else {
            flush_logs(out, &mut pending_logs);
            if !prose.is_empty() {
                prose.push('\n');
            }
            prose.push_str(&sanitizer.sanitize(&sanitized));
        }
        index += 1;
    }
    flush_logs(out, &mut pending_logs);
    if !prose.trim().is_empty() {
        render_markdown_text(out, &prose);
        rendered = true;
    }
    if !rendered && !text.trim().is_empty() {
        render_markdown_text(out, &sanitizer.sanitize(text));
    }
    out.push_str("</div>");
}

pub(super) fn is_oai_mem_citation_start(line: &str) -> bool {
    line.trim_start().starts_with("<oai-mem-citation>")
}

pub(super) fn collect_oai_mem_citation(lines: &[&str], start: usize) -> (String, usize) {
    let mut block = Vec::new();
    let mut index = start;
    while index < lines.len() {
        let sanitized = utils::sanitize_line(lines[index]);
        let is_end = sanitized.trim_end().ends_with("</oai-mem-citation>");
        block.push(sanitized);
        index += 1;
        if is_end {
            break;
        }
    }
    (block.join("\n"), index)
}

pub(super) fn render_markdown_text(out: &mut String, text: &str) {
    let lines: Vec<_> = text.trim().lines().collect();
    for group in
        lines.chunk_by(|left, right| is_preformatted_line(left) == is_preformatted_line(right))
    {
        if is_preformatted_line(group[0]) {
            render_preformatted_block(out, group);
        } else {
            let markdown = group.join("\n");
            if !markdown.trim().is_empty() {
                render_markdown_blocks(out, &markdown);
            }
        }
    }
}

pub(super) fn render_markdown_blocks(out: &mut String, text: &str) {
    let mut events = Vec::new();
    let mut link_safety_stack = Vec::new();
    let mut dropped_image_depth = 0usize;
    let mut code_block: Option<Option<String>> = None;
    let mut code = String::new();
    for event in Parser::new_ext(text, markdown_options()) {
        if let Some(language) = code_block.as_ref() {
            match event {
                Event::End(TagEnd::CodeBlock) => {
                    events.push(trusted_html_event(render_code_block_html(
                        &code,
                        language.as_deref(),
                    )));
                    code.clear();
                    code_block = None;
                }
                Event::Text(value)
                | Event::Code(value)
                | Event::Html(value)
                | Event::InlineHtml(value)
                | Event::InlineMath(value)
                | Event::DisplayMath(value) => code.push_str(&value),
                Event::SoftBreak | Event::HardBreak => code.push('\n'),
                _ => {}
            }
            continue;
        }
        if dropped_image_depth > 0 {
            match event {
                Event::Start(Tag::Image { .. }) => dropped_image_depth += 1,
                Event::End(TagEnd::Image) => dropped_image_depth -= 1,
                _ => {}
            }
            continue;
        }
        match event {
            Event::Start(Tag::CodeBlock(kind)) => {
                code_block = Some(code_block_language(kind));
            }
            Event::Start(Tag::Link { link_type, dest_url, title, id }) => {
                let safe = is_safe_markdown_link(&dest_url);
                link_safety_stack.push(safe);
                if safe {
                    events.push(
                        Event::Start(Tag::Link { link_type, dest_url, title, id }).into_static(),
                    );
                }
            }
            Event::End(TagEnd::Link) => {
                if link_safety_stack.pop() == Some(true) {
                    events.push(Event::End(TagEnd::Link));
                }
            }
            Event::Start(Tag::Image { .. }) => {
                dropped_image_depth += 1;
            }
            Event::End(TagEnd::Image) if dropped_image_depth > 0 => {
                dropped_image_depth -= 1;
            }
            Event::Html(raw) | Event::InlineHtml(raw) => {
                events.push(Event::Text(raw.into_static()));
            }
            other => events.push(other.into_static()),
        }
    }
    if let Some(language) = code_block.take() {
        events.push(trusted_html_event(render_code_block_html(&code, language.as_deref())));
    }
    html::push_html(out, events.into_iter());
}

pub(super) fn markdown_options() -> Options {
    let mut options = Options::empty();
    options.insert(Options::ENABLE_TABLES);
    options.insert(Options::ENABLE_STRIKETHROUGH);
    options.insert(Options::ENABLE_TASKLISTS);
    options.insert(Options::ENABLE_GFM);
    options
}

pub(super) fn trusted_html_event(value: String) -> Event<'static> {
    Event::Html(CowStr::Boxed(value.into_boxed_str()))
}

pub(super) fn code_block_language(kind: CodeBlockKind<'_>) -> Option<String> {
    match kind {
        CodeBlockKind::Indented => None,
        CodeBlockKind::Fenced(info) => {
            let language = info.split_whitespace().next().unwrap_or("").trim();
            if is_fence_language_tag(language) { Some(language.to_string()) } else { None }
        }
    }
}

pub(super) fn render_code_block_html(text: &str, language: Option<&str>) -> String {
    let code = dedent_code_block(text);
    if language.is_some_and(|lang| lang.eq_ignore_ascii_case("mermaid")) && !code.trim().is_empty()
    {
        return render_mermaid_block_html(&code);
    }
    let mut out = String::new();
    out.push_str("<pre class=\"code-block\"><code");
    if let Some(language) = language {
        out.push_str(" class=\"language-");
        out.push_str(&escape_html(language));
        out.push('"');
    }
    out.push('>');
    out.push_str(&escape_html(&code));
    out.push_str("</code></pre>");
    out
}

fn render_mermaid_block_html(code: &str) -> String {
    let mut out = String::new();
    out.push_str("<figure class=\"mermaid-block\" data-mermaid-block>");
    out.push_str("<div class=\"mermaid-toolbar\" data-mermaid-toolbar hidden>");
    out.push_str("<span class=\"mermaid-badge\">Mermaid</span>");
    out.push_str("<div class=\"mermaid-tabs\">");
    out.push_str("<button type=\"button\" class=\"mermaid-tab is-active\" data-mermaid-view=\"diagram\" aria-pressed=\"true\">Diagram</button>");
    out.push_str("<button type=\"button\" class=\"mermaid-tab\" data-mermaid-view=\"code\" aria-pressed=\"false\">Code</button>");
    out.push_str("</div></div>");
    out.push_str("<div class=\"mermaid-diagram\" data-mermaid-diagram role=\"img\" aria-label=\"Mermaid diagram\" hidden></div>");
    out.push_str("<pre class=\"code-block mermaid-source\" data-mermaid-source><code class=\"language-mermaid\">");
    out.push_str(&escape_html(code));
    out.push_str("</code></pre></figure>");
    out
}

pub(super) fn is_safe_markdown_link(url: &str) -> bool {
    let trimmed = url.trim();
    if trimmed.starts_with('#') {
        return trimmed.len() > 1;
    }
    let Some((scheme, rest)) = trimmed.split_once(':') else {
        return false;
    };
    match scheme.to_ascii_lowercase().as_str() {
        "http" | "https" => rest.starts_with("//") && rest.len() > 2,
        "mailto" => !rest.trim().is_empty() && !rest.starts_with("//"),
        _ => false,
    }
}

pub(super) fn render_preformatted_block(out: &mut String, lines: &[&str]) {
    out.push_str("<pre class=\"preformatted\">");
    for (index, line) in lines.iter().enumerate() {
        if index > 0 {
            out.push('\n');
        }
        out.push_str(&escape_html(line.trim_end()));
    }
    out.push_str("</pre>");
}

pub(super) fn is_preformatted_line(line: &str) -> bool {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return false;
    }
    trimmed
        .chars()
        .any(|ch| matches!(ch, '┌' | '┐' | '└' | '┘' | '├' | '┤' | '┬' | '┴' | '┼' | '│' | '─'))
}

pub(super) fn dedent_code_block(text: &str) -> String {
    let lines: Vec<&str> = text.trim_matches('\n').lines().collect();
    let indent = lines
        .iter()
        .filter(|line| !line.trim().is_empty())
        .map(|line| line.chars().take_while(|ch| *ch == ' ' || *ch == '\t').count())
        .min()
        .unwrap_or(0);
    lines
        .iter()
        .map(|line| line.chars().skip(indent).collect::<String>())
        .collect::<Vec<_>>()
        .join("\n")
}

pub(super) fn is_fence_language_tag(line: &str) -> bool {
    !line.is_empty()
        && line.len() <= 32
        && line.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '+')
}

pub(super) fn render_tool_group<T>(
    out: &mut String,
    items: &[T],
    render: impl Fn(&mut String, &T),
) {
    if items.len() == 1 {
        render(out, &items[0]);
        return;
    }
    if items.is_empty() {
        return;
    }
    out.push_str("<details class=\"tool-group\"><summary>");
    out.push_str(CHEVRON_SVG);
    out.push_str(&escape_html(&format!("{} tool executions", items.len())));
    out.push_str("<span class=\"count\">");
    out.push_str(&items.len().to_string());
    out.push_str("</span></summary><div class=\"tool-group-items\">");
    for item in items {
        render(out, item);
    }
    out.push_str("</div></details>");
}

pub(super) fn render_structured_execution(out: &mut String, execution: &StructuredToolExecution) {
    let primary = execution
        .events
        .iter()
        .find(|event| event.kind != "tool_result")
        .unwrap_or(&execution.events[0]);
    let name = primary.name.as_deref().unwrap_or_else(|| structured_kind_label(&primary.kind));
    out.push_str("<details class=\"log\"><summary>");
    out.push_str(CHEVRON_SVG);
    out.push_str("<span class=\"badge\">");
    out.push_str(structured_kind_badge(&primary.kind));
    out.push_str("</span><span class=\"lname\">");
    out.push_str(&escape_html(name));
    out.push_str("</span>");
    if execution.paired {
        out.push_str("<span class=\"relation\">call + result</span>");
    }
    out.push_str("</summary><pre>");
    for (index, event) in execution.events.iter().enumerate() {
        if index > 0 {
            out.push('\n');
        }
        render_structured_event_text(out, event);
    }
    out.push_str("</pre></details>");
}

pub(super) fn render_structured_event_text(out: &mut String, event: &PublicToolEvent) {
    out.push_str(if event.kind == "tool_result" { "Result" } else { "Call" });
    out.push_str(": ");
    out.push_str(&escape_html(structured_kind_label(&event.kind)));
    if let Some(name) = event.name.as_deref() {
        out.push_str(" · ");
        out.push_str(&escape_html(name));
    }
    if let Some(target) = event.target.as_deref() {
        out.push_str("\nTarget: ");
        out.push_str(&escape_html(target));
    }
    if let Some(status) = event.status.as_deref() {
        out.push_str("\nStatus: ");
        out.push_str(&escape_html(status));
    }
    if let Some(summary) = event.summary.as_deref() {
        out.push_str("\nSummary: ");
        out.push_str(&escape_html(summary));
    }
}

pub(super) fn structured_kind_badge(kind: &str) -> &'static str {
    match kind {
        "command" => "command",
        "search" => "search",
        "file_read" => "read",
        "file_write" => "write",
        "tool_result" => "result",
        _ => "tool",
    }
}

pub(super) fn structured_kind_label(kind: &str) -> &'static str {
    match kind {
        "command" => "Command",
        "search" => "Search",
        "file_read" => "File read",
        "file_write" => "File write",
        "tool_result" => "Tool result",
        _ => "Tool call",
    }
}

pub(super) fn render_log_segment(out: &mut String, text: &str, sanitizer: &PathSanitizer) {
    let cleaned = sanitizer.sanitize(text);
    let (badge, name) = log_badge_and_name(&cleaned);
    out.push_str("<details class=\"log\"><summary>");
    out.push_str(CHEVRON_SVG);
    out.push_str("<span class=\"badge\">");
    out.push_str(&escape_html(badge));
    out.push_str("</span><span class=\"lname\">");
    out.push_str(&escape_html(&name));
    out.push_str("</span></summary><pre>");
    out.push_str(&escape_html(&cleaned));
    out.push_str("</pre></details>");
}

pub(super) fn log_badge_and_name(text: &str) -> (&'static str, String) {
    let summary = log_summary(text);
    if let Some(rest) = summary.strip_prefix("Tool call: ") {
        return ("tool", rest.to_string());
    }
    if let Some(rest) = summary.strip_prefix("Tool result: ") {
        return ("result", rest.to_string());
    }
    if let Some(rest) = summary.strip_prefix("Tool use: ") {
        return ("tool", rest.to_string());
    }
    if let Some(name) = summary.strip_suffix(" result") {
        return ("result", name.to_string());
    }
    if summary == "Citation" {
        return ("citation", summary);
    }
    if summary == "System log" {
        return ("system", summary);
    }
    ("log", summary)
}

pub(super) fn is_tool_message(content: &str) -> bool {
    let trimmed = content.trim();
    if trimmed.is_empty() {
        return false;
    }
    is_agent_tool_line(trimmed.lines().next().unwrap_or(""))
}

pub(super) fn is_log_line(line: &str) -> bool {
    is_agent_tool_line(line) || is_xml_tag_line(line)
}

pub(super) fn is_agent_tool_line(line: &str) -> bool {
    let trimmed = line.trim();
    if trimmed.starts_with("[tool:")
        || trimmed.starts_with("[tool_result:")
        || trimmed.starts_with("[tool_use:")
    {
        return true;
    }
    if !trimmed.starts_with('[') {
        return false;
    }
    let Some(end) = trimmed.find(']') else {
        return false;
    };
    if end <= 1 {
        return false;
    }
    let after = trimmed[end + 1..].trim_start();
    after.is_empty() || after.starts_with('{') || after.starts_with("->")
}

pub(super) fn is_xml_tag_line(line: &str) -> bool {
    let trimmed = line.trim();
    trimmed.starts_with('<')
        && trimmed.ends_with('>')
        && trimmed.len() > 2
        && !trimmed[1..trimmed.len() - 1].contains(' ')
}

pub(super) fn log_summary(text: &str) -> String {
    let trimmed = text.trim_start();
    let first_line = trimmed.lines().next().unwrap_or(trimmed);
    for (prefix, label) in
        [("[tool:", "Tool call"), ("[tool_result:", "Tool result"), ("[tool_use:", "Tool use")]
    {
        if let Some(name) = first_line
            .strip_prefix(prefix)
            .and_then(|rest| rest.split(']').next())
            .filter(|name| !name.trim().is_empty())
        {
            return format!("{label}: {name}");
        }
    }
    if let Some(name) = bracket_tool_name(first_line) {
        if first_line[name.len() + 2..].trim_start().starts_with("->") {
            return format!("{name} result");
        }
        return name.to_string();
    }
    if is_xml_tag_line(first_line) {
        if first_line.contains("oai-mem-citation") {
            return "Citation".to_string();
        }
        return "System log".to_string();
    }
    "Log".to_string()
}

pub(super) fn bracket_tool_name(line: &str) -> Option<&str> {
    let trimmed = line.trim();
    if !trimmed.starts_with('[') {
        return None;
    }
    let end = trimmed.find(']')?;
    if end <= 1 {
        return None;
    }
    Some(&trimmed[1..end])
}
