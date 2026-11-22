use super::*;
use crate::domain::ai_practice::{
    AiPracticeAgentState, AiPracticeMessage, AiPracticeModule, AiPracticeQuestionId,
};
use axum::{
    extract::Form,
    response::{Html, Redirect},
};
use pulldown_cmark::{html::push_html, CodeBlockKind, CowStr, Event, Options, Parser, Tag, TagEnd};
use std::{
    convert::Infallible,
    time::{Duration, Instant},
};
use tokio::sync::broadcast::Receiver as BroadcastReceiver;

const STYLE: &str = include_str!("watch.css");

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

fn markdown(source: &str) -> String {
    markdown_with_card_source(source, None)
}

fn study_image(source: &str, destination: &str) -> Option<String> {
    if source.contains(['\\', '\0'])
        || destination.is_empty()
        || destination.starts_with('/')
        || destination.contains([':', '\\', '\0', '?', '#'])
    {
        return None;
    }
    let (directory, _) = source.rsplit_once('/').unwrap_or(("", source));
    let directory = directory.strip_prefix("flashcards/").unwrap_or(directory);
    let mut segments = directory
        .split('/')
        .filter(|segment| !segment.is_empty())
        .collect::<Vec<_>>();
    if segments
        .iter()
        .any(|segment| matches!(*segment, "." | ".."))
    {
        return None;
    }
    for segment in destination.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                segments.pop()?;
            }
            value => segments.push(value),
        }
    }
    if segments.is_empty() {
        return None;
    }
    let encoded = segments
        .into_iter()
        .map(|segment| url::form_urlencoded::byte_serialize(segment.as_bytes()).collect::<String>())
        .collect::<Vec<_>>()
        .join("/");
    Some(format!("/api/v1/study/assets/{encoded}"))
}

fn markdown_with_card_source(source: &str, card_source: Option<&str>) -> String {
    let source = normalize_latex_delimiters(source);
    let options = Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_MATH;
    let parsed = Parser::new_ext(&source, options).collect::<Vec<_>>();
    let mut events = Vec::with_capacity(parsed.len());
    let mut index = 0;
    while index < parsed.len() {
        match &parsed[index] {
            Event::Start(Tag::CodeBlock(CodeBlockKind::Fenced(info)))
                if info
                    .split_whitespace()
                    .next()
                    .is_some_and(|language| language.eq_ignore_ascii_case("svg")) =>
            {
                let mut svg = String::new();
                let mut cursor = index + 1;
                while cursor < parsed.len() {
                    match &parsed[cursor] {
                        Event::Text(text) => svg.push_str(text),
                        Event::End(TagEnd::CodeBlock) => break,
                        _ => {}
                    }
                    cursor += 1;
                }
                let closed = cursor < parsed.len();
                if closed && crate::domain::svg::safe_svg(&svg) {
                    events.push(Event::InlineHtml(CowStr::Boxed(
                        format!(r#"<div class="watch-diagram">{svg}</div>"#).into_boxed_str(),
                    )));
                    index = cursor + 1;
                    continue;
                }
                if closed {
                    events.push(Event::InlineHtml(CowStr::Borrowed(
                        r#"<p class="watch-note">此 SVG 不符合安全绘图格式，已保留源码。</p>"#,
                    )));
                }
                let end = if closed { cursor + 1 } else { parsed.len() };
                events.extend(parsed[index..end].iter().cloned());
                index = end;
                continue;
            }
            Event::InlineMath(latex) => {
                events.push(math_event(latex, false));
                index += 1;
                continue;
            }
            Event::DisplayMath(latex) => {
                events.push(math_event(latex, true));
                index += 1;
                continue;
            }
            _ => {}
        }
        match parsed[index].clone() {
            Event::Html(raw) | Event::InlineHtml(raw) => {
                events.push(Event::Text(CowStr::Boxed(raw.to_string().into_boxed_str())));
            }
            Event::Start(Tag::Image {
                link_type,
                dest_url,
                title,
                id,
            }) => {
                let name = if let Some(name) = dest_url.strip_prefix("hyz-bank-asset:") {
                    Some(name)
                } else if !dest_url.contains([':', '\\', '\0', '?', '#'])
                    && dest_url.split('/').any(|segment| segment == "assets")
                {
                    dest_url.rsplit('/').next()
                } else {
                    None
                };
                let safe = name
                    .filter(|name| {
                        crate::application::question_bank::images::asset_type(name).is_ok()
                    })
                    .map(|name| format!("/api/v1/question-bank/assets/{name}"))
                    .or_else(|| card_source.and_then(|source| study_image(source, &dest_url)))
                    .unwrap_or_default();
                events.push(Event::Start(Tag::Image {
                    link_type,
                    dest_url: CowStr::from(safe),
                    title,
                    id,
                }));
            }
            Event::Start(Tag::Link {
                link_type,
                dest_url,
                title,
                id,
            }) => {
                let safe = if dest_url.starts_with('/')
                    && !dest_url.starts_with("//")
                    && !dest_url.contains('\\')
                {
                    dest_url
                } else {
                    CowStr::Borrowed("")
                };
                events.push(Event::Start(Tag::Link {
                    link_type,
                    dest_url: safe,
                    title,
                    id,
                }));
            }
            other => events.push(other),
        }
        index += 1;
    }
    let mut result = String::new();
    push_html(&mut result, events.into_iter());
    for alignment in ["left", "center", "right"] {
        for cell in ["th", "td"] {
            result = result.replace(
                &format!("<{cell} style=\"text-align: {alignment}\">"),
                &format!("<{cell} class=\"watch-align-{alignment}\">"),
            );
        }
    }
    result = result.replace("<table>", r#"<div class="watch-table"><table>"#);
    result = result.replace("</table>", "</table></div>");
    result
}

fn inline_markdown(source: &str) -> String {
    let rendered = markdown(source);
    let Some(rest) = rendered.strip_prefix("<p>") else {
        return rendered;
    };
    let Some(inner) = rest
        .strip_suffix("</p>\n")
        .or_else(|| rest.strip_suffix("</p>"))
    else {
        return rendered;
    };
    if inner.contains("<p>") {
        rendered
    } else {
        inner.to_owned()
    }
}

fn math_event(latex: &str, display: bool) -> Event<'static> {
    let class = if display {
        "watch-math watch-math-display"
    } else {
        "watch-math watch-math-inline"
    };
    let rendered = mathml(latex, display)
        .map(|mathml| {
            format!(
                r#"<span class="{class}" data-latex="{}">{mathml}</span>"#,
                escape(latex)
            )
        })
        .unwrap_or_else(|| format!(r#"<span class="watch-math-raw">{}</span>"#, escape(latex)));
    Event::InlineHtml(CowStr::Boxed(rendered.into_boxed_str()))
}

fn mathml(latex: &str, display: bool) -> Option<String> {
    let style = if display {
        latex2mathml::DisplayStyle::Block
    } else {
        latex2mathml::DisplayStyle::Inline
    };
    let mathml = latex2mathml::latex_to_mathml(latex, style).ok()?;
    // The converter writes bare comparison operators as raw text nodes.
    let mathml = mathml
        .replace("<mo><</mo>", "<mo>&lt;</mo>")
        .replace("<mo>></mo>", "<mo>&gt;</mo>");
    safe_mathml(&mathml).then_some(mathml)
}

fn safe_mathml(source: &str) -> bool {
    const MATHML_NAMESPACE: &str = "http://www.w3.org/1998/Math/MathML";
    const ALLOWED_ELEMENTS: &[&str] = &[
        "math",
        "mfrac",
        "mi",
        "mn",
        "mo",
        "mover",
        "mroot",
        "mrow",
        "mspace",
        "msqrt",
        "mstyle",
        "msub",
        "msubsup",
        "msup",
        "mtable",
        "mtd",
        "mtext",
        "mtr",
        "munder",
        "munderover",
    ];
    const ALLOWED_ATTRIBUTES: &[&str] = &[
        "columnalign",
        "display",
        "displaystyle",
        "mathvariant",
        "stretchy",
        "width",
    ];
    if source.len() > 32_768 {
        return false;
    }
    let Ok(document) = roxmltree::Document::parse(source) else {
        return false;
    };
    let root = document.root_element();
    if root.tag_name().name() != "math" || root.tag_name().namespace() != Some(MATHML_NAMESPACE) {
        return false;
    }
    root.descendants()
        .filter(|node| node.is_element())
        .all(|node| {
            let tag = node.tag_name();
            if tag.namespace() != Some(MATHML_NAMESPACE) || !ALLOWED_ELEMENTS.contains(&tag.name())
            {
                return false;
            }
            node.attributes().all(|attribute| {
                ALLOWED_ATTRIBUTES.contains(&attribute.name())
                    && !attribute.value().contains(['<', '>', '&'])
                    && !attribute.value().to_ascii_lowercase().contains("url(")
            })
        })
}

fn opens_fence(line: &str) -> Option<(char, usize)> {
    let marker = line.chars().next()?;
    if marker != '`' && marker != '~' {
        return None;
    }
    let length = line.chars().take_while(|c| *c == marker).count();
    (length >= 3).then_some((marker, length))
}

fn closes_fence(line: &str, marker: char, length: usize) -> bool {
    let run = line.chars().take_while(|c| *c == marker).count();
    run >= length && line.chars().skip(run).all(|c| c.is_whitespace())
}

/// AI replies often write `\(...\)` and `\[...\]`; normalize those to the
/// dollar delimiters that pulldown-cmark math mode understands. Fenced and
/// indented code keep their literal source.
fn normalize_latex_delimiters(source: &str) -> String {
    let mut output = String::with_capacity(source.len());
    let mut fence: Option<(char, usize)> = None;
    for line in source.split_inclusive('\n') {
        let indent = line.chars().take_while(|c| *c == ' ').count();
        let trimmed = line.trim_start_matches(' ');
        if let Some((marker, length)) = fence {
            output.push_str(line);
            if closes_fence(trimmed, marker, length) {
                fence = None;
            }
            continue;
        }
        if indent <= 3 {
            if let Some((marker, length)) = opens_fence(trimmed) {
                fence = Some((marker, length));
                output.push_str(line);
                continue;
            }
        }
        if line.starts_with("    ") || line.starts_with('\t') {
            output.push_str(line);
        } else {
            output.push_str(&normalize_inline_latex(line));
        }
    }
    output
}

fn normalize_inline_latex(line: &str) -> String {
    let chars = line.chars().collect::<Vec<_>>();
    let mut output = String::with_capacity(line.len());
    let mut code_ticks = 0usize;
    let mut index = 0;
    while index < chars.len() {
        if chars[index] == '`' {
            let mut end = index;
            while end < chars.len() && chars[end] == '`' {
                end += 1;
            }
            let run = end - index;
            if code_ticks == 0 {
                code_ticks = run;
            } else if code_ticks == run {
                code_ticks = 0;
            }
            output.extend(chars[index..end].iter());
            index = end;
            continue;
        }
        if chars[index] == '\\' && code_ticks == 0 {
            let mut end = index;
            while end < chars.len() && chars[end] == '\\' {
                end += 1;
            }
            let count = end - index;
            if count % 2 == 1 && end < chars.len() && matches!(chars[end], '(' | ')' | '[' | ']') {
                output.extend(std::iter::repeat_n('\\', count - 1));
                output.push_str(if matches!(chars[end], '(' | ')') {
                    "$"
                } else {
                    "$$"
                });
                index = end + 1;
                continue;
            }
            output.extend(std::iter::repeat_n('\\', count));
            index = end;
            continue;
        }
        output.push(chars[index]);
        index += 1;
    }
    output
}

fn push_review_message(
    html: &mut String,
    previous: &mut Option<&'static str>,
    role: &str,
    content: &str,
) {
    if content.trim().is_empty() {
        return;
    }
    let label = if role == "user" { "提问" } else { "AI" };
    push_ai_role(html, label, previous);
    html.push_str(&markdown(content));
}

#[cfg(test)]
fn render_review<'a>(messages: impl IntoIterator<Item = (&'a str, &'a str)>) -> String {
    let mut html = String::new();
    let mut previous: Option<&'static str> = None;
    for (role, content) in messages {
        push_review_message(&mut html, &mut previous, role, content);
    }
    html
}

fn push_ai_role(html: &mut String, label: &'static str, previous: &mut Option<&'static str>) {
    if *previous == Some(label) {
        return;
    }
    html.push_str(&format!(r#"<div class="watch-ai-role">{label}</div>"#));
    *previous = Some(label);
}

fn render_tool_activity(messages: &[&AiPracticeMessage]) -> String {
    let tools = messages
        .iter()
        .filter_map(|message| message.tool.as_ref())
        .collect::<Vec<_>>();
    let Some(last) = tools.last() else {
        return String::new();
    };
    let status = if tools.iter().any(|tool| tool.status == "running") {
        "running"
    } else if tools.iter().any(|tool| tool.status == "failed") {
        "failed"
    } else if tools.iter().all(|tool| tool.status == "stopped") {
        "stopped"
    } else {
        "completed"
    };
    let command = if last.detail.trim().is_empty() {
        last.name.as_str()
    } else {
        last.detail.as_str()
    };
    let command = command.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut html = format!(
        r#"<details class="watch-tool-history watch-tool-{status}"><summary><span class="watch-tool-command">{}</span></summary><div class="watch-tool-list">"#,
        escape(&command)
    );
    for tool in tools {
        let detail = if tool.detail.trim().is_empty() {
            String::new()
        } else {
            format!(
                r#"<pre class="watch-tool-detail">{}</pre>"#,
                escape(&tool.detail)
            )
        };
        html.push_str(&format!(
            r#"<div class="watch-tool-item"><div class="watch-tool-name">{} · {}</div>{detail}</div>"#,
            escape(&tool.name),
            escape(&tool.status),
        ));
    }
    html.push_str("</div></details>");
    html
}

/// Render an AI practice transcript for the watch. Consecutive tool messages
/// stay in one collapsible activity row whose summary is the latest command.
fn render_ai_state(state: &AiPracticeAgentState) -> String {
    let mut html = String::new();
    let mut previous: Option<&'static str> = None;
    let mut index = 0;
    while index < state.messages.len() {
        if state.messages[index].tool.is_some() {
            let start = index;
            while index < state.messages.len() && state.messages[index].tool.is_some() {
                index += 1;
            }
            let tools = state.messages[start..index].iter().collect::<Vec<_>>();
            html.push_str(&render_tool_activity(&tools));
            for message in &state.messages[start..index] {
                if message.content.trim().is_empty() {
                    continue;
                }
                let label = if message.role == "user" {
                    "提问"
                } else {
                    "AI"
                };
                push_ai_role(&mut html, label, &mut previous);
                html.push_str(&markdown(&message.content));
            }
            continue;
        }
        let message = &state.messages[index];
        if !message.content.trim().is_empty() {
            let label = if message.role == "user" {
                "提问"
            } else {
                "AI"
            };
            push_ai_role(&mut html, label, &mut previous);
            html.push_str(&markdown(&message.content));
        }
        index += 1;
    }
    if !state.partial.trim().is_empty() {
        push_ai_role(&mut html, "AI", &mut previous);
        html.push_str(&format!(
            r#"<div class="watch-ai-partial">{}<span class="watch-ai-cursor"></span></div>"#,
            markdown(&state.partial)
        ));
    } else if state.status == "running" {
        push_ai_role(&mut html, "AI", &mut previous);
        html.push_str(r#"<p class="watch-ai-thinking">正在思考…</p>"#);
    }
    if let Some(error) = state
        .error
        .as_deref()
        .filter(|value| !value.trim().is_empty())
    {
        html.push_str(&format!(
            r#"<p class="watch-ai-error">出错：{}</p>"#,
            escape(error)
        ));
    }
    if html.is_empty() {
        html.push_str(
            r#"<p class="watch-ai-empty">还没有 AI 解析。输入问题后点击发送，AI 会开始解题。</p>"#,
        );
    }
    html
}

fn option_parts(markdown: &str) -> (String, Vec<(String, String)>) {
    let mut preamble = String::new();
    let mut options: Vec<(String, String)> = Vec::new();
    for line in markdown.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let candidate = trimmed
            .strip_prefix("- ")
            .or_else(|| trimmed.strip_prefix("* "))
            .unwrap_or(trimmed);
        let parsed = candidate
            .split_once(['.', '．', '、', ' '])
            .and_then(|(label, rest)| {
                (label.len() == 1
                    && label.bytes().all(|byte| byte.is_ascii_uppercase())
                    && !rest.trim().is_empty())
                .then(|| (label.to_owned(), rest.trim().to_owned()))
            });
        match parsed {
            Some((label, text)) => options.push((label, text)),
            None => {
                if let Some((_, text)) = options.last_mut() {
                    text.push('\n');
                    text.push_str(trimmed);
                } else {
                    if !preamble.is_empty() {
                        preamble.push('\n');
                    }
                    preamble.push_str(trimmed);
                }
            }
        }
    }
    (preamble, options)
}

fn render_question_options(
    options_markdown: &str,
    correct: &[String],
    chosen: &[String],
) -> Option<String> {
    let (preamble, options) = option_parts(options_markdown);
    if options.len() < 2 {
        return None;
    }
    let mut html = String::new();
    if !preamble.trim().is_empty() {
        html.push_str(&inline_markdown(preamble.trim()));
    }
    html.push_str(r#"<ul class="watch-options">"#);
    for (label, text) in options {
        let is_correct = correct.iter().any(|choice| choice == &label);
        let is_wrong = !is_correct && chosen.iter().any(|choice| choice == &label);
        let class = if is_correct {
            " watch-option-correct"
        } else if is_wrong {
            " watch-option-wrong"
        } else {
            ""
        };
        html.push_str(&format!(
            r#"<li class="watch-option{class}"><span class="watch-option-label">{label}</span>{}</li>"#,
            inline_markdown(&text)
        ));
    }
    html.push_str("</ul>");
    Some(html)
}

fn render_ai_options(options: &[serde_json::Value], correct: Option<u8>) -> String {
    let mut html = String::from(r#"<ul class="watch-options">"#);
    for (index, option) in options.iter().enumerate() {
        let Some(text) = option.as_str() else {
            continue;
        };
        let letter = char::from(b'A' + u8::try_from(index.min(25)).unwrap_or(0));
        let class = if correct == Some(index as u8) {
            " watch-option-correct"
        } else {
            ""
        };
        html.push_str(&format!(
            r#"<li class="watch-option{class}"><span class="watch-option-label">{letter}</span>{}</li>"#,
            inline_markdown(text)
        ));
    }
    html.push_str("</ul>");
    html
}

fn ai_module_key(module: AiPracticeModule) -> &'static str {
    match module {
        AiPracticeModule::DataAnalysis => "data_analysis",
        AiPracticeModule::LogicJudgment => "logic_judgment",
        AiPracticeModule::QuantitativeRelations => "quantitative_relations",
    }
}

fn append_ai_conversation(
    body: &mut String,
    route_module: &str,
    wire_module: &str,
    id: &str,
    index: usize,
    csrf: &str,
    state: Option<&AiPracticeAgentState>,
) {
    let empty = AiPracticeAgentState {
        status: String::new(),
        messages: Vec::new(),
        partial: String::new(),
        error: None,
    };
    let state = state.unwrap_or(&empty);
    let rendered = render_ai_state(state);
    let started = !state.messages.is_empty()
        || !state.partial.trim().is_empty()
        || state.status == "running"
        || state.error.is_some();
    let (label, placeholder) = if started {
        ("继续追问", "例如：这一步为什么？")
    } else {
        ("向 AI 提问", "例如：请解答本题")
    };
    let events = format!("/watch/{route_module}/item/{id}/{index}/events");
    body.push_str(&format!(
        r#"<details class="watch-fold watch-ai"><summary>AI 解析与追问</summary><div class="watch-ai-transcript" id="watch-ai-transcript">{rendered}</div><form class="watch-ai-composer" id="watch-ai-composer" data-events="{}" data-module="{}" data-session="{}" data-index="{index}" data-csrf="{}"><label for="watch-ai-message">{label}</label><textarea id="watch-ai-message" name="message" rows="2" enterkeyhint="send" placeholder="{placeholder}"></textarea><div class="watch-ai-actions"><button type="submit" id="watch-ai-send">发送</button><button type="button" id="watch-ai-stop" hidden>停止</button></div><p class="watch-ai-status" id="watch-ai-status" role="status"></p></form><noscript><p class="watch-note">发送 AI 提问需要 JavaScript。</p></noscript></details><script src="/watch/ai.js" defer></script>"#,
        escape(&events),
        escape(wire_module),
        escape(id),
        escape(csrf),
    ));
}

/// Render the tool calls of a running question-bank AI review. The watch shows
/// one folded activity row with the latest command clamped to two lines.
fn render_question_tools(
    progress: &[crate::adapters::outbound::question_bank_ai::AiReviewStreamEventV1],
) -> String {
    struct Tool {
        id: String,
        name: String,
        status: String,
        command: String,
    }
    let mut tools: Vec<Tool> = Vec::new();
    for event in progress {
        let payload = &event.payload;
        let id = payload
            .get("item_id")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default();
        let name = payload
            .get("tool")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("工具");
        match event.kind.as_str() {
            "tool_started" => {
                let command = payload
                    .get("details")
                    .and_then(|details| details.get("command"))
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or_default()
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ");
                if let Some(tool) = tools.iter_mut().rev().find(|tool| tool.id == id) {
                    tool.name = name.to_owned();
                    tool.status = "running".to_owned();
                    tool.command = command;
                } else {
                    tools.push(Tool {
                        id: id.to_owned(),
                        name: name.to_owned(),
                        status: "running".to_owned(),
                        command,
                    });
                }
            }
            "tool_finished" => {
                if let Some(tool) = tools.iter_mut().rev().find(|tool| tool.id == id) {
                    tool.status = payload
                        .get("status")
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or("completed")
                        .to_owned();
                }
            }
            _ => {}
        }
    }
    let Some(last) = tools.last() else {
        return String::new();
    };
    let status = if tools.iter().any(|tool| tool.status == "running") {
        "running"
    } else if tools.iter().any(|tool| tool.status == "failed") {
        "failed"
    } else if tools.iter().all(|tool| tool.status == "stopped") {
        "stopped"
    } else {
        "completed"
    };
    let command = if last.command.trim().is_empty() {
        last.name.as_str()
    } else {
        last.command.as_str()
    };
    let mut html = format!(
        r#"<details class="watch-tool-history watch-tool-{status}"><summary><span class="watch-tool-command">{}</span></summary><div class="watch-tool-list">"#,
        escape(command)
    );
    for tool in &tools {
        let detail = if tool.command.trim().is_empty() {
            String::new()
        } else {
            format!(
                r#"<pre class="watch-tool-detail">{}</pre>"#,
                escape(&tool.command)
            )
        };
        html.push_str(&format!(
            r#"<div class="watch-tool-item"><div class="watch-tool-name">{} · {}</div>{detail}</div>"#,
            escape(&tool.name),
            escape(&tool.status),
        ));
    }
    html.push_str("</div></details>");
    html
}

#[derive(Serialize)]
struct WatchQuestionAiEvent {
    html: String,
    status: String,
    error: Option<String>,
    has_messages: bool,
}

fn render_question_ai_state(
    review: Option<&crate::domain::question_bank::AiReviewState>,
    progress: &[crate::adapters::outbound::question_bank_ai::AiReviewStreamEventV1],
    partial: &str,
    live_status: Option<&str>,
) -> WatchQuestionAiEvent {
    let status = live_status
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .or_else(|| review.map(|review| review.status.clone()))
        .unwrap_or_else(|| "unavailable".to_owned());
    let error = review
        .and_then(|review| review.error.clone())
        .filter(|value| !value.trim().is_empty());
    let has_messages = review.is_some_and(|review| !review.messages.is_empty());
    let tools = render_question_tools(progress);
    let mut html = String::new();
    let mut previous: Option<&'static str> = None;
    let mut tools_rendered = false;
    if let Some(review) = review {
        let last_user = review
            .messages
            .iter()
            .rposition(|message| message.role == "user");
        if !tools.is_empty() && status != "running" {
            if let Some(index) = last_user {
                for message in &review.messages[..=index] {
                    push_review_message(&mut html, &mut previous, &message.role, &message.content);
                }
                html.push_str(&tools);
                tools_rendered = true;
                for message in &review.messages[index + 1..] {
                    push_review_message(&mut html, &mut previous, &message.role, &message.content);
                }
            } else {
                for message in &review.messages {
                    push_review_message(&mut html, &mut previous, &message.role, &message.content);
                }
            }
        } else {
            for message in &review.messages {
                push_review_message(&mut html, &mut previous, &message.role, &message.content);
            }
        }
    }
    if !tools_rendered && !tools.is_empty() {
        html.push_str(&tools);
    }
    if status == "running" {
        if partial.trim().is_empty() {
            html.push_str(r#"<p class="watch-ai-thinking">正在生成…</p>"#);
        } else {
            push_ai_role(&mut html, "AI", &mut previous);
            html.push_str(&format!(
                r#"<div class="watch-ai-partial">{}<span class="watch-ai-cursor"></span></div>"#,
                markdown(partial)
            ));
        }
    }
    if let Some(error) = error.as_deref() {
        html.push_str(&format!(
            r#"<p class="watch-ai-error">出错：{}</p>"#,
            escape(error)
        ));
    }
    if html.is_empty() {
        html.push_str(if status == "unavailable" {
            r#"<p class="watch-ai-empty">AI 解析暂不可用。</p>"#
        } else {
            r#"<p class="watch-ai-empty">还没有 AI 解析。输入问题后点击发送，AI 会开始解题。</p>"#
        });
    }
    WatchQuestionAiEvent {
        html,
        status,
        error,
        has_messages,
    }
}

fn append_question_ai(
    body: &mut String,
    route_module: &str,
    question_id: &str,
    csrf: &str,
    review: Option<&crate::domain::question_bank::AiReviewState>,
    available: bool,
) {
    if !available {
        body.push_str(
            r#"<details class="watch-fold watch-ai"><summary>AI 解析与追问</summary><p class="watch-ai-empty">AI 解析暂不可用。</p></details>"#,
        );
        return;
    }
    let snapshot = render_question_ai_state(review, &[], "", None);
    let started = snapshot.has_messages || snapshot.status == "running";
    let (label, action) = if started {
        ("继续追问", "发送追问")
    } else {
        ("生成 AI 解析", "生成 AI 解析")
    };
    let placeholder = if started {
        "例如：这一步为什么？"
    } else {
        "可留空直接生成，或输入你的问题"
    };
    let endpoint = format!("/api/v1/question-bank/practice/questions/{question_id}/ai");
    let events = format!("/watch/{route_module}/question/{question_id}/ai/events");
    let state_url = format!("/watch/{route_module}/question/{question_id}/ai/state");
    let stop = format!("{endpoint}/stop");
    let running = snapshot.status == "running";
    let send_hidden = if running { " hidden" } else { "" };
    let stop_hidden = if running { "" } else { " hidden" };
    let delete_hidden = if running || !started { " hidden" } else { "" };
    body.push_str(&format!(
        r#"<details class="watch-fold watch-ai watch-question-ai"><summary>AI 解析与追问</summary><div class="watch-ai-transcript" id="watch-ai-transcript">{rendered}</div><form class="watch-ai-composer" id="watch-ai-composer" data-events="{}" data-state="{}" data-endpoint="{}" data-stop="{}" data-csrf="{}" data-started="{started}"><label for="watch-ai-message">{label}</label><textarea id="watch-ai-message" name="message" rows="2" enterkeyhint="send" placeholder="{placeholder}"></textarea><div class="watch-ai-actions"><button type="submit" id="watch-ai-send"{send_hidden}>{action}</button><button type="button" id="watch-ai-stop"{stop_hidden}>停止</button><button type="button" id="watch-ai-delete"{delete_hidden}>删除</button></div><p class="watch-ai-status" id="watch-ai-status" role="status"></p></form><noscript><p class="watch-note">生成 AI 解析需要 JavaScript。</p></noscript></details><script src="/watch/question-ai.js" defer></script>"#,
        escape(&events),
        escape(&state_url),
        escape(&endpoint),
        escape(&stop),
        escape(csrf),
        rendered = snapshot.html,
    ));
}

async fn append_related_card(
    body: &mut String,
    flashcards: &crate::application::flashcards::FlashcardApplication,
    question_id: &str,
) {
    let Ok(cards) = flashcards.cards_by_source_question(question_id).await else {
        return;
    };
    let Some(card) = cards.into_iter().find(|card| card.active) else {
        return;
    };
    for (title, text) in [
        ("卡片正面", card.front_markdown.as_str()),
        ("卡片背面", card.back_markdown.as_str()),
    ] {
        if text.trim().is_empty() {
            continue;
        }
        body.push_str(&format!(
            "<details class=\"watch-fold\"><summary>{title}</summary>{}</details>",
            markdown_with_card_source(text, Some(&card.source_file))
        ));
    }
}

fn history_time(timestamp: i64) -> String {
    chrono::DateTime::from_timestamp_millis(timestamp)
        .map(|value| {
            value
                .with_timezone(
                    &chrono::FixedOffset::east_opt(8 * 3600).expect("valid fixed offset"),
                )
                .format("%Y-%m-%d %H:%M")
                .to_string()
        })
        .unwrap_or_else(|| "时间未知".to_owned())
}

fn history_matches(module: &str, mode: &crate::domain::question_bank::PracticeMode) -> bool {
    (module == "drill") == matches!(mode, crate::domain::question_bank::PracticeMode::Drill)
}

async fn authorize_watch_read(state: &AppState, headers: &HeaderMap) -> Result<(), Response> {
    let fetch_site = headers
        .get("sec-fetch-site")
        .and_then(|value| value.to_str().ok());
    if fetch_site.is_some_and(|value| value != "same-origin" && value != "none") {
        return Err(forbidden_json());
    }
    require_admin(state, headers, AdminRequirement::Normal)
        .await
        .map(|_| ())
}

fn page(title: &str, body: &str) -> Html<String> {
    page_with_math(title, body, false)
}

fn math_page(title: &str, body: &str) -> Html<String> {
    page_with_math(title, body, true)
}

fn page_with_math(title: &str, body: &str, math: bool) -> Html<String> {
    let assets = if math {
        r#"<link rel="stylesheet" href="/watch/katex.css"><script defer src="/watch/katex.js"></script><script defer src="/watch/math.js"></script>"#
    } else {
        ""
    };
    Html(format!(
        r#"<!doctype html><html lang="zh-CN"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><title>{}</title><style>{STYLE}</style>{assets}</head><body><main>{body}</main></body></html>"#,
        escape(title)
    ))
}

pub(super) async fn entry(State(state): State<AppState>, headers: HeaderMap) -> Html<String> {
    if authorize_watch_read(&state, &headers).await.is_ok() {
        let mut body = String::from("<h1>专项训练</h1><nav>");
        for (path, title) in [
            ("module", "模块训练"),
            ("drill", "专项练习"),
            ("data-analysis", "资料分析"),
            ("logic", "判断推理"),
            ("quantitative", "数量关系"),
        ] {
            body.push_str(&format!(r#"<a href="/watch/{path}">{title}</a>"#));
        }
        body.push_str("</nav>");
        return page("专项训练", &body);
    }
    page(
        "手表登录",
        &format!(
            r#"<h1>手表登录</h1><form method="post" action="/watch/login"><input type="hidden" name="csrf" value="{}"><label>管理员密码 <input name="password" type="password" required></label><button>登录</button></form>"#,
            escape(&state.csrf_token)
        ),
    )
}

pub(super) async fn style() -> impl IntoResponse {
    (
        [(header::CONTENT_TYPE, "text/css; charset=utf-8")],
        include_str!("watch.css"),
    )
}

pub(super) async fn katex_style() -> impl IntoResponse {
    (
        [
            (header::CONTENT_TYPE, "text/css; charset=utf-8"),
            (header::CACHE_CONTROL, DEFAULT_ASSET_CACHE_CONTROL),
        ],
        include_bytes!("../../../../frontend/katex/katex.min.css").as_slice(),
    )
}

pub(super) async fn katex_script() -> impl IntoResponse {
    (
        [
            (header::CONTENT_TYPE, "text/javascript; charset=utf-8"),
            (header::CACHE_CONTROL, DEFAULT_ASSET_CACHE_CONTROL),
        ],
        include_bytes!("../../../../frontend/katex/katex.min.js").as_slice(),
    )
}

pub(super) async fn math_script() -> impl IntoResponse {
    (
        [
            (header::CONTENT_TYPE, "text/javascript; charset=utf-8"),
            (header::CACHE_CONTROL, DEFAULT_ASSET_CACHE_CONTROL),
        ],
        include_str!("watch-math.js"),
    )
}

pub(super) async fn ai_script() -> impl IntoResponse {
    (
        [
            (header::CONTENT_TYPE, "text/javascript; charset=utf-8"),
            (header::CACHE_CONTROL, DEFAULT_ASSET_CACHE_CONTROL),
        ],
        include_str!("watch-ai.js"),
    )
}

pub(super) async fn question_ai_script() -> impl IntoResponse {
    (
        [
            (header::CONTENT_TYPE, "text/javascript; charset=utf-8"),
            (header::CACHE_CONTROL, DEFAULT_ASSET_CACHE_CONTROL),
        ],
        include_str!("watch-question-ai.js"),
    )
}

pub(super) async fn font(
    State(state): State<AppState>,
    Path(font): Path<String>,
    headers: HeaderMap,
) -> Response {
    if font.is_empty()
        || font.contains("..")
        || !font
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || "_-.".contains(character))
    {
        return StatusCode::NOT_FOUND.into_response();
    }
    asset_response(
        &state.assets,
        &format!("fonts/{font}"),
        &headers,
        IMMUTABLE_ASSET_CACHE_CONTROL,
    )
}

pub(super) async fn module(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(module): Path<String>,
) -> Response {
    if let Err(response) = authorize_watch_read(&state, &headers).await {
        return response;
    }
    let title = match module.as_str() {
        "module" => "模块训练",
        "drill" => "专项练习",
        "logic" => "判断推理",
        "quantitative" => "数量关系",
        "data-analysis" => "资料分析",
        _ => return StatusCode::NOT_FOUND.into_response(),
    };
    let mut body = format!(r#"<a href="/watch">‹ 返回</a><h1>{title}</h1><nav>"#);
    for (view, label) in [
        ("wrong", "我的错题"),
        ("favorites", "我的收藏"),
        ("history", "练习记录"),
    ] {
        if view == "wrong" && !matches!(module.as_str(), "module" | "drill") {
            continue;
        }
        body.push_str(&format!(r#"<a href="/watch/{module}/{view}">{label}</a>"#));
    }
    body.push_str("</nav>");
    page(title, &body).into_response()
}

pub(super) async fn list(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((module, view)): Path<(String, String)>,
    bank: Option<axum::Extension<Arc<crate::application::question_bank::QuestionBankApplication>>>,
    favorites: Option<axum::Extension<Arc<crate::application::ai_practice::AiPracticeFavorites>>>,
) -> Response {
    if let Err(response) = authorize_watch_read(&state, &headers).await {
        return response;
    }
    if matches!(module.as_str(), "logic" | "quantitative" | "data-analysis") {
        return ai_list(
            &state,
            &module,
            &view,
            favorites.map(|axum::Extension(service)| service),
        )
        .await;
    }
    if !matches!(module.as_str(), "module" | "drill") {
        return StatusCode::NOT_FOUND.into_response();
    }
    let Some(axum::Extension(bank)) = bank else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            page("读取失败", "题库暂不可用"),
        )
            .into_response();
    };
    if view == "history" {
        let Ok(sessions) = bank.practice_history().await else {
            return (
                StatusCode::SERVICE_UNAVAILABLE,
                page("读取失败", "练习记录暂不可用"),
            )
                .into_response();
        };
        let mut body = format!(r#"<a href="/watch/{module}">‹ 返回</a><h1>练习记录</h1><nav>"#);
        let mut count = 0;
        for session in sessions {
            let belongs = history_matches(&module, &session.mode);
            if !belongs || uuid::Uuid::parse_str(&session.id).is_err() {
                continue;
            }
            count += 1;
            let label = session
                .collection_title
                .as_deref()
                .or(session.module.as_deref())
                .unwrap_or("练习记录");
            let status = match session.status.as_str() {
                "active" => "进行中",
                "completed" => "已完成",
                _ => "状态未知",
            };
            body.push_str(&format!(
                r#"<a href="/watch/{module}/record/{}">{} · {} 题<br><small>{} · {status}</small></a>"#,
                session.id, escape(label), session.items.len(), history_time(session.created_at)
            ));
        }
        if count == 0 {
            body.push_str("<p>暂无记录</p>");
        }
        body.push_str("</nav>");
        return page("练习记录", &body).into_response();
    }
    let (mode, title) = match view.as_str() {
        "wrong" => (
            crate::domain::question_bank::PracticeMode::Wrong,
            "我的错题",
        ),
        "favorites" => (
            crate::domain::question_bank::PracticeMode::Favorite,
            "我的收藏",
        ),
        _ => return StatusCode::NOT_FOUND.into_response(),
    };
    let result = bank
        .practice_browse(mode, None, None, None, &Default::default())
        .await;
    let Ok(items) = result else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            page("读取失败", "题库暂不可用"),
        )
            .into_response();
    };
    let mut body = format!(r#"<a href="/watch/{module}">‹ 返回</a><h1>{title}</h1><nav>"#);
    if items.is_empty() {
        body.push_str("<p>暂无内容</p>");
    }
    for item in items {
        if uuid::Uuid::parse_str(&item.question_id).is_err() {
            continue;
        }
        body.push_str(&format!(
            r#"<a href="/watch/{module}/question/{}?source={view}">{} · 第 {} 题</a>"#,
            item.question_id,
            escape(&item.paper_title),
            item.number
        ));
    }
    body.push_str("</nav>");
    page(title, &body).into_response()
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct QuestionNavigation {
    record: Option<String>,
    source: Option<String>,
}

pub(super) async fn question(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((module, id)): Path<(String, String)>,
    axum::extract::Query(navigation): axum::extract::Query<QuestionNavigation>,
    bank: Option<axum::Extension<Arc<crate::application::question_bank::QuestionBankApplication>>>,
    ai: Option<
        axum::Extension<Arc<crate::adapters::outbound::question_bank_ai::QuestionBankAiService>>,
    >,
) -> Response {
    if let Err(response) = authorize_watch_read(&state, &headers).await {
        return response;
    }
    if !matches!(module.as_str(), "module" | "drill") {
        return StatusCode::NOT_FOUND.into_response();
    }
    let Some(axum::Extension(bank)) = bank else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            page("读取失败", "题库暂不可用"),
        )
            .into_response();
    };
    let Ok(detail) = bank.practice_question_detail(&id).await else {
        return (
            StatusCode::NOT_FOUND,
            page("读取失败", "题目不存在或暂不可用"),
        )
            .into_response();
    };
    let mut neighbors: Option<(String, Option<String>, Option<String>)> = None;
    let mut chosen_answer = Vec::new();
    let back = if let Some(record) = navigation.record.as_deref() {
        if uuid::Uuid::parse_str(record).is_err() {
            return StatusCode::BAD_REQUEST.into_response();
        }
        let Ok(workspace) = bank.practice_workspace(record).await else {
            return (
                StatusCode::NOT_FOUND,
                page("读取失败", "练习记录不存在或暂不可用"),
            )
                .into_response();
        };
        if !history_matches(&module, &workspace.session.mode) {
            return StatusCode::NOT_FOUND.into_response();
        }
        let ids = workspace
            .questions
            .iter()
            .map(|question| &question.item.question_id)
            .collect::<Vec<_>>();
        let Some(position) = ids.iter().position(|value| value.as_str() == id) else {
            return StatusCode::NOT_FOUND.into_response();
        };
        chosen_answer = workspace.questions[position].item.answer.clone();
        neighbors = Some((
            format!("record={record}"),
            position.checked_sub(1).map(|i| ids[i].to_string()),
            ids.get(position + 1).map(|id| id.to_string()),
        ));
        format!("/watch/{module}/record/{record}")
    } else if let Some(source) = navigation.source.as_deref() {
        let mode = match source {
            "favorites" => crate::domain::question_bank::PracticeMode::Favorite,
            "wrong" => crate::domain::question_bank::PracticeMode::Wrong,
            _ => return StatusCode::BAD_REQUEST.into_response(),
        };
        let Ok(items) = bank
            .practice_browse(mode, None, None, None, &Default::default())
            .await
        else {
            return (
                StatusCode::SERVICE_UNAVAILABLE,
                page("读取失败", "题库暂不可用"),
            )
                .into_response();
        };
        let ids = items
            .iter()
            .map(|item| item.question_id.as_str())
            .collect::<Vec<_>>();
        let Some(position) = ids.iter().position(|value| *value == id) else {
            return StatusCode::NOT_FOUND.into_response();
        };
        neighbors = Some((
            format!("source={source}"),
            position.checked_sub(1).map(|i| ids[i].to_owned()),
            ids.get(position + 1).map(|value| (*value).to_owned()),
        ));
        format!("/watch/{module}/{source}")
    } else {
        format!("/watch/{module}")
    };
    let mut body = format!(
        r#"<a href="{back}">‹ 返回</a><h1>第 {} 题</h1>"#,
        detail.item.number
    );
    let question_id = detail.item.question_id.clone();
    for material in detail.materials {
        body.push_str("<h2>材料</h2>");
        body.push_str(&markdown(&material.markdown));
    }
    let options = render_question_options(
        &detail.question.options_markdown,
        &detail.correct_answer,
        &chosen_answer,
    )
    .unwrap_or_else(|| markdown(&detail.question.options_markdown));
    let answer = if detail.correct_answer.is_empty() {
        "暂无答案".to_owned()
    } else {
        escape(&detail.correct_answer.join("、"))
    };
    let explanation = if detail.explanation.trim().is_empty() {
        "<p>暂无解析</p>".to_owned()
    } else {
        markdown(&detail.explanation)
    };
    body.push_str(&format!(
        "{}{options}<h2>答案</h2><p class=\"watch-answer\">{answer}</p><details class=\"watch-fold\" open><summary>原始解析</summary>{explanation}</details>",
        markdown(&detail.question.stem)
    ));
    match ai {
        Some(axum::Extension(ai)) => {
            let review = ai.state(&id).await.ok();
            append_question_ai(
                &mut body,
                &module,
                &id,
                &state.csrf_token,
                review.as_ref(),
                true,
            );
        }
        None => append_question_ai(&mut body, &module, &id, &state.csrf_token, None, false),
    }
    if let Some(flashcards) = state.flashcards.as_ref() {
        append_related_card(&mut body, flashcards, &question_id).await;
    }
    if let Some((context, previous, next)) = neighbors {
        body.push_str("<nav>");
        for (label, target) in [("‹ 上一题", previous), ("下一题 ›", next)] {
            if let Some(target) = target.filter(|id| uuid::Uuid::parse_str(id).is_ok()) {
                body.push_str(&format!(
                    r#"<a href="/watch/{module}/question/{target}?{context}">{label}</a>"#
                ));
            }
        }
        body.push_str("</nav>");
    }
    math_page("题目详情", &body).into_response()
}

pub(super) async fn record(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((module, id)): Path<(String, String)>,
    bank: Option<axum::Extension<Arc<crate::application::question_bank::QuestionBankApplication>>>,
) -> Response {
    if let Err(response) = authorize_watch_read(&state, &headers).await {
        return response;
    }
    if matches!(module.as_str(), "logic" | "quantitative" | "data-analysis") {
        return ai_record(&state, &module, &id).await;
    }
    if !matches!(module.as_str(), "module" | "drill") {
        return StatusCode::NOT_FOUND.into_response();
    }
    let Some(axum::Extension(bank)) = bank else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            page("读取失败", "题库暂不可用"),
        )
            .into_response();
    };
    let Ok(workspace) = bank.practice_workspace(&id).await else {
        return (
            StatusCode::NOT_FOUND,
            page("读取失败", "练习记录不存在或暂不可用"),
        )
            .into_response();
    };
    let belongs = history_matches(&module, &workspace.session.mode);
    if !belongs {
        return StatusCode::NOT_FOUND.into_response();
    }
    let mut body = format!(r#"<a href="/watch/{module}/history">‹ 返回</a><h1>练习记录</h1><nav>"#);
    if workspace.questions.is_empty() {
        body.push_str("<p>暂无题目</p>");
    }
    for question in workspace.questions {
        if uuid::Uuid::parse_str(&question.item.question_id).is_err() {
            continue;
        }
        body.push_str(&format!(
            r#"<a href="/watch/{module}/question/{}?record={id}">{} · 第 {} 题</a>"#,
            question.item.question_id,
            escape(&question.paper_title),
            question.item.number
        ));
    }
    body.push_str("</nav>");
    page("练习记录", &body).into_response()
}

async fn ai_history(state: &AppState, module: &str) -> Result<serde_json::Value, ()> {
    match module {
        "logic" => state
            .logic_judgment
            .as_ref()
            .ok_or(())?
            .execute(crate::application::logic_judgment::LogicJudgmentOperation::History)
            .await
            .map_err(|_| ()),
        "quantitative" => state
            .quantitative_relations
            .as_ref()
            .ok_or(())?
            .execute(
                crate::application::quantitative_relations::QuantitativeRelationsOperation::History,
            )
            .await
            .map_err(|_| ()),
        "data-analysis" => serde_json::to_value(
            state
                .data_analysis
                .as_ref()
                .ok_or(())?
                .history()
                .await
                .map_err(|_| ())?,
        )
        .map_err(|_| ()),
        _ => Err(()),
    }
}

async fn ai_result(state: &AppState, module: &str, id: &str) -> Result<serde_json::Value, ()> {
    if uuid::Uuid::parse_str(id).is_err() {
        return Err(());
    }
    match module {
        "logic" => state
            .logic_judgment
            .as_ref()
            .ok_or(())?
            .execute(
                crate::application::logic_judgment::LogicJudgmentOperation::Result(id.to_owned()),
            )
            .await
            .map_err(|_| ()),
        "quantitative" => state
            .quantitative_relations
            .as_ref()
            .ok_or(())?
            .execute(
                crate::application::quantitative_relations::QuantitativeRelationsOperation::Result(
                    id.to_owned(),
                ),
            )
            .await
            .map_err(|_| ()),
        "data-analysis" => serde_json::to_value(
            state
                .data_analysis
                .as_ref()
                .ok_or(())?
                .result(id)
                .await
                .map_err(|_| ())?,
        )
        .map_err(|_| ()),
        _ => Err(()),
    }
}

fn ai_module(module: &str) -> Option<crate::domain::ai_practice::AiPracticeModule> {
    use crate::domain::ai_practice::AiPracticeModule;
    match module {
        "logic" => Some(AiPracticeModule::LogicJudgment),
        "quantitative" => Some(AiPracticeModule::QuantitativeRelations),
        "data-analysis" => Some(AiPracticeModule::DataAnalysis),
        _ => None,
    }
}

async fn ai_list(
    state: &AppState,
    module: &str,
    view: &str,
    favorites: Option<Arc<crate::application::ai_practice::AiPracticeFavorites>>,
) -> Response {
    if view == "favorites" {
        let Some(expected) = ai_module(module) else {
            return StatusCode::NOT_FOUND.into_response();
        };
        let Some(service) = favorites else {
            return (
                StatusCode::SERVICE_UNAVAILABLE,
                page("读取失败", "收藏暂不可用"),
            )
                .into_response();
        };
        let Ok(items) = service.list().await else {
            return (
                StatusCode::SERVICE_UNAVAILABLE,
                page("读取失败", "收藏暂不可用"),
            )
                .into_response();
        };
        let mut body = format!(r#"<a href="/watch/{module}">‹ 返回</a><h1>我的收藏</h1><nav>"#);
        let mut count = 0;
        for item in items
            .into_iter()
            .filter(|item| item.module == expected && item.is_valid())
        {
            if uuid::Uuid::parse_str(&item.session_id).is_err() {
                continue;
            }
            count += 1;
            let Ok(result) = ai_result(state, module, &item.session_id).await else {
                body.push_str("<p>收藏题目暂不可用</p>");
                continue;
            };
            let Some(question) = result
                .get("questions")
                .and_then(|v| v.as_array())
                .and_then(|v| v.get(item.question))
            else {
                body.push_str("<p>收藏题目不存在</p>");
                continue;
            };
            let title = question
                .get("question")
                .and_then(|v| v.as_str())
                .unwrap_or("题目");
            body.push_str(&format!(
                r#"<a href="/watch/{module}/item/{}/{}?source=favorites">{}</a>"#,
                item.session_id,
                item.question,
                escape(title)
            ));
        }
        if count == 0 {
            body.push_str("<p>暂无收藏</p>");
        }
        body.push_str("</nav>");
        return page("我的收藏", &body).into_response();
    }
    if view != "history" {
        return StatusCode::NOT_FOUND.into_response();
    }
    let Ok(history) = ai_history(state, module).await else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            page("读取失败", "练习记录暂不可用"),
        )
            .into_response();
    };
    let Some(entries) = history.as_array() else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            page("读取失败", "练习记录格式无效"),
        )
            .into_response();
    };
    let mut body = format!(r#"<a href="/watch/{module}">‹ 返回</a><h1>练习记录</h1><nav>"#);
    if entries.is_empty() {
        body.push_str("<p>暂无记录</p>");
    }
    for entry in entries {
        let Some(id) = entry
            .get("id")
            .and_then(|v| v.as_str())
            .filter(|s| uuid::Uuid::parse_str(s).is_ok())
        else {
            continue;
        };
        let total = entry.get("total").and_then(|v| v.as_u64()).unwrap_or(0);
        let time = entry
            .get("ended_at_ms")
            .and_then(|value| value.as_i64())
            .map(history_time)
            .unwrap_or_else(|| "时间未知".to_owned());
        body.push_str(&format!(
            r#"<a href="/watch/{module}/record/{id}">练习记录 · {total} 题<br><small>{time}</small></a>"#
        ));
    }
    body.push_str("</nav>");
    page("练习记录", &body).into_response()
}

async fn ai_record(state: &AppState, module: &str, id: &str) -> Response {
    let Ok(result) = ai_result(state, module, id).await else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            page("读取失败", "练习记录暂不可用"),
        )
            .into_response();
    };
    let Some(questions) = result.get("questions").and_then(|v| v.as_array()) else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            page("读取失败", "题目格式无效"),
        )
            .into_response();
    };
    let mut body = format!(r#"<a href="/watch/{module}/history">‹ 返回</a><h1>练习记录</h1><nav>"#);
    if questions.is_empty() {
        body.push_str("<p>暂无题目</p>");
    }
    for (index, question) in questions.iter().enumerate() {
        let title = question
            .get("question")
            .and_then(|v| v.as_str())
            .unwrap_or("题目");
        body.push_str(&format!(
            r#"<a href="/watch/{module}/item/{id}/{index}">{} · {}</a>"#,
            index + 1,
            escape(title)
        ));
    }
    body.push_str("</nav>");
    page("练习记录", &body).into_response()
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct AiItemNavigation {
    source: Option<String>,
}

pub(super) async fn ai_item(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((module, id, index)): Path<(String, String, usize)>,
    axum::extract::Query(navigation): axum::extract::Query<AiItemNavigation>,
    agent: Option<axum::Extension<Arc<crate::application::ai_practice::AiPracticeAgent>>>,
    favorites: Option<axum::Extension<Arc<crate::application::ai_practice::AiPracticeFavorites>>>,
) -> Response {
    if let Err(response) = authorize_watch_read(&state, &headers).await {
        return response;
    }
    let Some(module_kind) = ai_module(&module) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let Ok(result) = ai_result(&state, &module, &id).await else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            page("读取失败", "题目暂不可用"),
        )
            .into_response();
    };
    let Some(question) = result
        .get("questions")
        .and_then(|v| v.as_array())
        .and_then(|items| items.get(index))
    else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let back = if navigation.source.as_deref() == Some("favorites") {
        format!("/watch/{module}/favorites")
    } else {
        format!("/watch/{module}/record/{id}")
    };
    let mut body = format!(r#"<a href="{back}">‹ 返回</a><h1>第 {} 题</h1>"#, index + 1);
    if let Some(materials) = result.get("materials").and_then(|value| value.as_array()) {
        let group = if module == "data-analysis" {
            index / crate::domain::data_analysis::QUIZ_PER_GROUP
        } else {
            0
        };
        if let Some(text) = materials
            .get(group)
            .and_then(|value| value.get("text"))
            .and_then(|value| value.as_str())
        {
            body.push_str("<h2>材料</h2>");
            body.push_str(&markdown(text));
        }
    }
    if let Some(text) = question.get("question").and_then(|v| v.as_str()) {
        body.push_str(&markdown(text));
    }
    let correct = question
        .get("correct_index")
        .and_then(|v| v.as_u64())
        .and_then(|v| u8::try_from(v).ok())
        .filter(|v| *v < 26);
    if let Some(options) = question.get("options").and_then(|v| v.as_array()) {
        body.push_str(&render_ai_options(options, correct));
    }
    if let Some(answer) = correct {
        body.push_str(&format!(
            "<h2>答案</h2><p class=\"watch-answer\">{}</p>",
            char::from(b'A' + answer)
        ));
    }
    if let Some(text) = question
        .get("explanation")
        .and_then(|v| v.as_str())
        .filter(|v| !v.is_empty())
    {
        body.push_str(&format!(
            "<details class=\"watch-fold\" open><summary>原始解析</summary>{}</details>",
            markdown(text)
        ));
    }
    if let Some(axum::Extension(agent)) = agent {
        let question_id = AiPracticeQuestionId {
            module: module_kind,
            session_id: id.clone(),
            question: index,
        };
        let agent_state = agent.state(&question_id).await.ok();
        append_ai_conversation(
            &mut body,
            &module,
            ai_module_key(module_kind),
            &id,
            index,
            &state.csrf_token,
            agent_state.as_ref(),
        );
    }
    for (key, title) in [("front", "卡片正面"), ("back", "卡片背面")] {
        if let Some(text) = question
            .get(key)
            .and_then(|v| v.as_str())
            .filter(|v| !v.is_empty())
        {
            body.push_str(&format!(
                "<details class=\"watch-fold\"><summary>{title}</summary>{}</details>",
                markdown_with_card_source(
                    text,
                    question.get("card_path").and_then(|value| value.as_str()),
                )
            ));
        }
    }
    if let Some(card) = question.get("related_card") {
        for (key, title) in [("front", "卡片正面"), ("back", "卡片背面")] {
            if let Some(text) = card
                .get(key)
                .and_then(|value| value.as_str())
                .filter(|value| !value.is_empty())
            {
                body.push_str(&format!(
                    "<details class=\"watch-fold\"><summary>{title}</summary>{}</details>",
                    markdown_with_card_source(
                        text,
                        question.get("card_path").and_then(|value| value.as_str())
                    )
                ));
            }
        }
    }
    let total = result
        .get("questions")
        .and_then(|value| value.as_array())
        .map_or(0, Vec::len);
    body.push_str("<nav>");
    if navigation.source.as_deref() == Some("favorites") {
        if let Some(axum::Extension(service)) = favorites {
            if let Ok(items) = service.list().await {
                let entries = items
                    .into_iter()
                    .filter(|item| item.module == module_kind && item.is_valid())
                    .map(|item| (item.session_id, item.question))
                    .collect::<Vec<_>>();
                if let Some(position) = entries
                    .iter()
                    .position(|(session, question)| session == &id && *question == index)
                {
                    for (label, target) in [
                        ("‹ 上一题", position.checked_sub(1)),
                        (
                            "下一题 ›",
                            (position + 1 < entries.len()).then_some(position + 1),
                        ),
                    ] {
                        if let Some(at) = target {
                            let (session, question) = &entries[at];
                            body.push_str(&format!(
                                r#"<a href="/watch/{module}/item/{session}/{question}?source=favorites">{label}</a>"#
                            ));
                        }
                    }
                }
            }
        }
    } else {
        if index > 0 {
            body.push_str(&format!(
                r#"<a href="/watch/{module}/item/{id}/{}">‹ 上一题</a>"#,
                index - 1
            ));
        }
        if index + 1 < total {
            body.push_str(&format!(
                r#"<a href="/watch/{module}/item/{id}/{}">下一题 ›</a>"#,
                index + 1
            ));
        }
    }
    body.push_str("</nav>");
    math_page("题目详情", &body).into_response()
}

#[derive(Serialize)]
struct WatchAiEvent {
    html: String,
    status: String,
    error: Option<String>,
}

impl From<&AiPracticeAgentState> for WatchAiEvent {
    fn from(state: &AiPracticeAgentState) -> Self {
        Self {
            html: render_ai_state(state),
            status: state.status.clone(),
            error: state.error.clone(),
        }
    }
}

struct WatchAiConnection {
    state: AppState,
    headers: HeaderMap,
    service: Arc<crate::application::ai_practice::AiPracticeAgent>,
    id: AiPracticeQuestionId,
    receiver: BroadcastReceiver<AiPracticeQuestionId>,
    snapshot: Option<AiPracticeAgentState>,
    last_emit: Instant,
    next_authorization: tokio::time::Instant,
}

pub(super) async fn ai_events(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((module, id, index)): Path<(String, String, usize)>,
    agent: Option<axum::Extension<Arc<crate::application::ai_practice::AiPracticeAgent>>>,
) -> Response {
    if let Err(response) = authorize_watch_read(&state, &headers).await {
        return response;
    }
    let Some(module_kind) = ai_module(&module) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let Some(axum::Extension(service)) = agent else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    let question_id = AiPracticeQuestionId {
        module: module_kind,
        session_id: id,
        question: index,
    };
    if !question_id.is_valid() {
        return StatusCode::BAD_REQUEST.into_response();
    }
    let snapshot = match service.state(&question_id).await {
        Ok(value) => value,
        Err(_) => return StatusCode::SERVICE_UNAVAILABLE.into_response(),
    };
    let receiver = service.subscribe();
    let connection = WatchAiConnection {
        state,
        headers,
        service,
        id: question_id,
        receiver,
        snapshot: Some(snapshot),
        last_emit: Instant::now() - Duration::from_millis(200),
        next_authorization: tokio::time::Instant::now() + Duration::from_secs(2),
    };
    let stream = futures_util::stream::unfold(connection, |mut connection| async move {
        loop {
            if let Some(snapshot) = connection.snapshot.take() {
                let data = serde_json::to_string(&WatchAiEvent::from(&snapshot)).ok()?;
                return Some((
                    Ok::<_, Infallible>(axum::response::sse::Event::default().data(data)),
                    connection,
                ));
            }
            let received = tokio::select! {
                value = connection.receiver.recv() => Some(value),
                _ = tokio::time::sleep_until(connection.next_authorization) => {
                    if authorize_watch_read(&connection.state, &connection.headers)
                        .await
                        .is_err()
                    {
                        return None;
                    }
                    connection.next_authorization =
                        tokio::time::Instant::now() + Duration::from_secs(2);
                    continue;
                }
            };
            match received {
                Some(Ok(changed)) if changed != connection.id => continue,
                Some(Err(tokio::sync::broadcast::error::RecvError::Closed)) => return None,
                Some(Ok(_)) | Some(Err(tokio::sync::broadcast::error::RecvError::Lagged(_))) => {
                    let mut snapshot = connection.service.state(&connection.id).await.ok()?;
                    if snapshot.status == "running" {
                        let window = Duration::from_millis(100);
                        let elapsed = connection.last_emit.elapsed();
                        if elapsed < window {
                            tokio::time::sleep(window - elapsed).await;
                            snapshot = connection.service.state(&connection.id).await.ok()?;
                        }
                    }
                    connection.last_emit = Instant::now();
                    let data = serde_json::to_string(&WatchAiEvent::from(&snapshot)).ok()?;
                    return Some((
                        Ok::<_, Infallible>(axum::response::sse::Event::default().data(data)),
                        connection,
                    ));
                }
                None => return None,
            }
        }
    });
    let mut response = axum::response::sse::Sse::new(stream)
        .keep_alive(
            axum::response::sse::KeepAlive::new()
                .interval(Duration::from_secs(15))
                .text("keepalive"),
        )
        .into_response();
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
        .headers_mut()
        .insert("x-accel-buffering", HeaderValue::from_static("no"));
    response
}

struct WatchQuestionAiConnection {
    state: AppState,
    headers: HeaderMap,
    service: Arc<crate::adapters::outbound::question_bank_ai::QuestionBankAiService>,
    identity: (String, String),
    receiver: BroadcastReceiver<crate::adapters::outbound::question_bank_ai::StreamMessage>,
    review: crate::domain::question_bank::AiReviewState,
    snapshot: Option<crate::adapters::outbound::question_bank_ai::AiReviewStreamSnapshot>,
    last_emit: Instant,
    next_authorization: tokio::time::Instant,
    _permit: tokio::sync::OwnedSemaphorePermit,
}

pub(super) async fn question_ai_events(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((module, id)): Path<(String, String)>,
    ai: Option<
        axum::Extension<Arc<crate::adapters::outbound::question_bank_ai::QuestionBankAiService>>,
    >,
) -> Response {
    if !matches!(module.as_str(), "module" | "drill") {
        return StatusCode::NOT_FOUND.into_response();
    }
    if let Err(response) = authorize_watch_read(&state, &headers).await {
        return response;
    }
    let Some(axum::Extension(service)) = ai else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    let scope = crate::adapters::outbound::question_bank_ai::AiReviewScope::Analysis;
    let Ok(identity) = service.stream_identity_in_scope(&id, scope).await else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    let Ok(permit) = service.stream_permit() else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    let Ok(review) = service.state_in_scope(&id, scope).await else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    let (snapshot, receiver) = service.stream_subscribe(&identity, &review.status);
    let connection = WatchQuestionAiConnection {
        state,
        headers,
        service,
        identity,
        receiver,
        review,
        snapshot: Some(snapshot),
        last_emit: Instant::now() - Duration::from_millis(200),
        next_authorization: tokio::time::Instant::now() + Duration::from_secs(2),
        _permit: permit,
    };
    let stream = futures_util::stream::unfold(connection, move |mut connection| async move {
        loop {
            if let Some(snapshot) = connection.snapshot.take() {
                let event = render_question_ai_state(
                    Some(&connection.review),
                    &snapshot.progress,
                    &snapshot.text,
                    Some(&snapshot.status),
                );
                let data = serde_json::to_string(&event).ok()?;
                return Some((
                    Ok::<_, Infallible>(axum::response::sse::Event::default().data(data)),
                    connection,
                ));
            }
            let received = tokio::select! {
                value = connection.receiver.recv() => Some(value),
                _ = tokio::time::sleep_until(connection.next_authorization) => {
                    if authorize_watch_read(&connection.state, &connection.headers)
                        .await
                        .is_err()
                    {
                        return None;
                    }
                    connection.next_authorization =
                        tokio::time::Instant::now() + Duration::from_secs(2);
                    continue;
                }
            };
            let message = match received {
                Some(Ok(message)) => message,
                Some(Err(tokio::sync::broadcast::error::RecvError::Closed)) => return None,
                Some(Err(tokio::sync::broadcast::error::RecvError::Lagged(_))) => {
                    if let Ok(review) = connection
                        .service
                        .state_in_scope(&connection.identity.0, scope)
                        .await
                    {
                        connection.review = review;
                    }
                    connection.snapshot = Some(
                        connection
                            .service
                            .stream_snapshot(&connection.identity, &connection.review.status),
                    );
                    continue;
                }
                None => return None,
            };
            if !crate::adapters::outbound::question_bank_ai::QuestionBankAiService::stream_matches(
                &message,
                &connection.identity,
            ) {
                continue;
            }
            if matches!(
                message.event.kind.as_str(),
                "run_finished" | "run_failed" | "run_stopped" | "reset"
            ) {
                if let Ok(review) = connection
                    .service
                    .state_in_scope(&connection.identity.0, scope)
                    .await
                {
                    connection.review = review;
                }
            }
            let mut snapshot = connection
                .service
                .stream_snapshot(&connection.identity, &connection.review.status);
            if snapshot.status == "running" {
                let window = Duration::from_millis(100);
                let elapsed = connection.last_emit.elapsed();
                if elapsed < window {
                    tokio::time::sleep(window - elapsed).await;
                    snapshot = connection
                        .service
                        .stream_snapshot(&connection.identity, &connection.review.status);
                }
            }
            connection.last_emit = Instant::now();
            connection.snapshot = Some(snapshot);
        }
    });
    let mut response = axum::response::sse::Sse::new(stream)
        .keep_alive(
            axum::response::sse::KeepAlive::new()
                .interval(Duration::from_secs(15))
                .text("keepalive"),
        )
        .into_response();
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
        .headers_mut()
        .insert("x-accel-buffering", HeaderValue::from_static("no"));
    response
}

pub(super) async fn question_ai_state(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((module, id)): Path<(String, String)>,
    ai: Option<
        axum::Extension<Arc<crate::adapters::outbound::question_bank_ai::QuestionBankAiService>>,
    >,
) -> Response {
    if !matches!(module.as_str(), "module" | "drill") {
        return StatusCode::NOT_FOUND.into_response();
    }
    if let Err(response) = authorize_watch_read(&state, &headers).await {
        return response;
    }
    let Some(axum::Extension(service)) = ai else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    let scope = crate::adapters::outbound::question_bank_ai::AiReviewScope::Analysis;
    match service.state_in_scope(&id, scope).await {
        Ok(review) => Json(render_question_ai_state(Some(&review), &[], "", None)).into_response(),
        Err(_) => StatusCode::SERVICE_UNAVAILABLE.into_response(),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct LoginForm {
    csrf: String,
    password: SecretString,
}

pub(super) async fn login(
    State(state): State<AppState>,
    headers: HeaderMap,
    form: Result<Form<LoginForm>, axum::extract::rejection::FormRejection>,
) -> Response {
    if !authorize_control_origin(&state, &headers, |value| {
        value == "application/x-www-form-urlencoded"
    }) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let Ok(Form(form)) = form else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    if !constant_time_equal(form.csrf.as_bytes(), state.csrf_token.as_bytes()) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let Some(admin) = state.admin.clone() else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    let result = tokio::task::spawn_blocking(move || {
        admin.login(&AdminLoginRequest {
            password: form.password,
        })
    })
    .await;
    let login = match result {
        Ok(Ok(login)) => login,
        Ok(Err(AdminError::RateLimited)) => {
            return (
                StatusCode::TOO_MANY_REQUESTS,
                page(
                    "登录失败",
                    "尝试次数过多，请稍后重试。<p><a href=\"/watch\">返回登录</a></p>",
                ),
            )
                .into_response()
        }
        Ok(Err(AdminError::Unavailable(_))) | Err(_) => {
            return (
                StatusCode::SERVICE_UNAVAILABLE,
                page(
                    "登录失败",
                    "认证服务暂不可用。<p><a href=\"/watch\">返回登录</a></p>",
                ),
            )
                .into_response()
        }
        Ok(Err(_)) => {
            return (
                StatusCode::UNAUTHORIZED,
                page(
                    "登录失败",
                    "密码不正确。<p><a href=\"/watch\">返回登录</a></p>",
                ),
            )
                .into_response()
        }
    };
    if login.must_change_password {
        return (StatusCode::FORBIDDEN, "请先在门户修改初始密码").into_response();
    }
    let Some(cookie) = session_cookie(login.token.expose(), state.tls) else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    let mut response = Redirect::to("/watch").into_response();
    response.headers_mut().insert(header::SET_COOKIE, cookie);
    response
}

#[cfg(test)]
mod tests {
    use super::{
        append_ai_conversation, append_question_ai, inline_markdown, markdown, render_ai_options,
        render_ai_state, render_question_ai_state, render_question_options, render_question_tools,
        render_review, study_image,
    };

    #[test]
    fn markdown_escapes_raw_html_and_unsafe_destinations() {
        let rendered = markdown("**重点** <script>alert(1)</script> [坏链接](javascript:alert%281%29) ![坏图](https://evil.example/a.png)");
        assert!(rendered.contains("<strong>重点</strong>"));
        assert!(rendered.contains("&lt;script&gt;"));
        assert!(!rendered.contains("<script>"));
        assert!(!rendered.contains("javascript:"));
        assert!(!rendered.contains("https://evil.example"));
    }

    #[test]
    fn card_source_images_strip_the_logical_flashcards_prefix() {
        assert_eq!(
            study_image(
                "flashcards/用户整理/数量关系/计数概率与最值/错题/cards.md",
                "../../../../images/chart.png"
            ),
            Some("/api/v1/study/assets/images/chart.png".into())
        );
    }

    #[test]
    fn markdown_rewrites_only_valid_local_question_bank_images() {
        let image = format!("{}.png", "a".repeat(64));
        let rendered = markdown(&format!("![图](../../assets/{image})"));
        assert!(rendered.contains(&format!("/api/v1/question-bank/assets/{image}")));
    }

    #[test]
    fn inline_markdown_drops_the_outer_paragraph_but_keeps_inline_content() {
        assert_eq!(inline_markdown("甲"), "甲");
        let math = inline_markdown("$x^2$");
        assert!(math.contains("<math"), "{math}");
        assert!(!math.starts_with("<p>"), "{math}");
        assert!(inline_markdown("第一段\n\n第二段").contains("<p>"));
    }

    #[test]
    fn review_skips_empty_messages_and_repeats_role_headers_only_on_change() {
        let body = render_review([
            ("user", "请解答"),
            ("assistant", ""),
            ("assistant", "**选 D**。"),
            ("assistant", "解析正文。"),
            ("user", "为什么？"),
        ]);
        assert_eq!(body.matches("watch-ai-role").count(), 3, "{body}");
        assert_eq!(
            body.matches(r#"<div class="watch-ai-role">AI</div>"#)
                .count(),
            1,
            "{body}"
        );
        assert_eq!(
            body.matches(r#"<div class="watch-ai-role">提问</div>"#)
                .count(),
            2,
            "{body}"
        );
        assert!(body.contains("<strong>选 D</strong>"), "{body}");
        assert!(body.contains("解析正文"), "{body}");
    }

    #[test]
    fn markdown_renders_inline_and_display_math_as_mathml() {
        let rendered = markdown(r"设 $m=\frac{3n}{7}$，则 $$\sqrt{3}$$");
        assert!(rendered.contains("<math"), "{rendered}");
        assert!(rendered.contains("<mfrac>"), "{rendered}");
        assert!(rendered.contains("<msqrt>"), "{rendered}");
        assert!(
            rendered.contains(r#"data-latex="m=\frac{3n}{7}""#),
            "{rendered}"
        );
    }

    #[test]
    fn markdown_accepts_backslash_latex_delimiters() {
        let rendered = markdown(r"\(a^2\) 与 \[b^2\]");
        assert!(rendered.contains("<msup>"), "{rendered}");
        assert!(rendered.contains("<math"), "{rendered}");
    }

    #[test]
    fn markdown_does_not_emit_raw_html_from_latex_text() {
        let rendered = markdown(r"$\text{</mtext><script>alert(1)</script>}$");
        assert!(!rendered.contains("<script>"), "{rendered}");
    }

    #[test]
    fn markdown_renders_safe_svg_fences_inline() {
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10"><rect width="10" height="10"/></svg>"#;
        let rendered = markdown(&format!("```svg\n{svg}\n```"));
        assert!(
            rendered.contains(r#"<div class="watch-diagram">"#),
            "{rendered}"
        );
        assert!(rendered.contains("<rect"), "{rendered}");
        assert!(!rendered.contains("language-svg"), "{rendered}");
    }

    #[test]
    fn markdown_keeps_unsafe_svg_fences_as_escaped_code() {
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg"><script>alert(1)</script></svg>"#;
        let rendered = markdown(&format!("```svg\n{svg}\n```"));
        assert!(rendered.contains("不符合安全绘图格式"), "{rendered}");
        assert!(!rendered.contains("<script>"), "{rendered}");
    }

    #[test]
    fn markdown_wraps_tables_and_moves_alignment_to_classes() {
        let rendered = markdown("| 年份 | 产量 |\n| --- | ---: |\n| 2019 | 3 |");
        assert!(
            rendered.contains(r#"<div class="watch-table">"#),
            "{rendered}"
        );
        assert!(rendered.contains("watch-align-right"), "{rendered}");
        assert!(!rendered.contains("style="), "{rendered}");
    }

    #[test]
    fn ai_state_groups_tool_activity_under_the_latest_command() {
        use crate::domain::ai_practice::{AiPracticeAgentState, AiPracticeMessage, AiPracticeTool};
        let state = AiPracticeAgentState {
            status: "running".into(),
            messages: vec![
                AiPracticeMessage {
                    role: "user".into(),
                    content: "请解答".into(),
                    tool: None,
                },
                AiPracticeMessage {
                    role: "assistant".into(),
                    content: String::new(),
                    tool: Some(AiPracticeTool {
                        name: "command".into(),
                        status: "completed".into(),
                        detail: "rg 卡片".into(),
                    }),
                },
                AiPracticeMessage {
                    role: "assistant".into(),
                    content: String::new(),
                    tool: Some(AiPracticeTool {
                        name: "command".into(),
                        status: "running".into(),
                        detail: "sed -n 1,120p 卡片.md".into(),
                    }),
                },
                AiPracticeMessage {
                    role: "assistant".into(),
                    content: "**答案 D**".into(),
                    tool: None,
                },
            ],
            partial: "继续推导".into(),
            error: None,
        };
        let html = render_ai_state(&state);
        assert_eq!(html.matches("watch-ai-role").count(), 2, "{html}");
        assert_eq!(html.matches("watch-tool-history").count(), 1, "{html}");
        assert!(html.contains("watch-tool-running"), "{html}");
        assert!(
            html.contains(r#"<span class="watch-tool-command">sed -n 1,120p 卡片.md</span>"#),
            "{html}"
        );
        assert_eq!(html.matches("watch-tool-item").count(), 2, "{html}");
        assert!(html.contains("command · completed"), "{html}");
        assert!(html.contains("<strong>答案 D</strong>"), "{html}");
        assert!(html.contains("watch-ai-partial"), "{html}");
        assert!(!html.contains("watch-ai-thinking"), "{html}");
    }

    #[test]
    fn ai_state_offers_a_composer_placeholder_when_empty() {
        use crate::domain::ai_practice::AiPracticeAgentState;
        let state = AiPracticeAgentState {
            status: "idle".into(),
            messages: Vec::new(),
            partial: String::new(),
            error: None,
        };
        let html = render_ai_state(&state);
        assert!(html.contains("还没有 AI 解析"), "{html}");
        assert!(!html.contains("watch-ai-thinking"), "{html}");
    }

    #[test]
    fn ai_conversation_is_available_without_saved_messages() {
        let mut body = String::new();
        append_ai_conversation(
            &mut body,
            "quantitative",
            "quantitative_relations",
            "session",
            0,
            "csrf",
            None,
        );
        assert!(body.contains("AI 解析与追问"), "{body}");
        assert!(body.contains("还没有 AI 解析"), "{body}");
        assert!(body.contains("向 AI 提问"), "{body}");
        assert!(body.contains("watch-ai-composer"), "{body}");
        assert!(
            body.contains("/watch/quantitative/item/session/0/events"),
            "{body}"
        );
    }

    #[test]
    fn question_ai_offers_generation_when_no_review_is_saved() {
        use crate::domain::question_bank::AiReviewState;
        let review = AiReviewState {
            question_id: "q".into(),
            status: "idle".into(),
            error: None,
            messages: Vec::new(),
        };
        let mut body = String::new();
        append_question_ai(
            &mut body,
            "module",
            "019a3d8e-1b32-7a60-9c83-f34217a6e210",
            "csrf",
            Some(&review),
            true,
        );
        assert!(body.contains("AI 解析与追问"), "{body}");
        assert!(body.contains("还没有 AI 解析"), "{body}");
        assert!(body.contains("生成 AI 解析"), "{body}");
        assert!(body.contains("watch-question-ai"), "{body}");
        assert!(body.contains("/watch/question-ai.js"), "{body}");
        assert!(
            body.contains(r#"<button type="button" id="watch-ai-delete" hidden>删除</button>"#),
            "{body}"
        );
        assert!(
            body.contains(
                "/api/v1/question-bank/practice/questions/019a3d8e-1b32-7a60-9c83-f34217a6e210/ai"
            ),
            "{body}"
        );
    }

    #[test]
    fn question_ai_exposes_delete_once_a_review_exists() {
        use crate::domain::question_bank::{AiReviewMessage, AiReviewState};
        let review = AiReviewState {
            question_id: "q".into(),
            status: "complete".into(),
            error: None,
            messages: vec![AiReviewMessage {
                id: 1,
                role: "assistant".into(),
                content: "答案 D。".into(),
                created_at: 0,
            }],
        };
        let mut body = String::new();
        append_question_ai(&mut body, "module", "q", "csrf", Some(&review), true);
        assert!(
            body.contains(r#"<button type="button" id="watch-ai-delete">删除</button>"#),
            "{body}"
        );
        assert!(body.contains("发送追问"), "{body}");
    }

    #[test]
    fn question_tools_group_under_the_latest_command() {
        use crate::adapters::outbound::question_bank_ai::AiReviewStreamEventV1;
        fn event(kind: &str, payload: serde_json::Value) -> AiReviewStreamEventV1 {
            AiReviewStreamEventV1 {
                version: 1,
                run_id: "run".into(),
                seq: 1,
                kind: kind.into(),
                timestamp_ms: 0,
                payload,
            }
        }
        let progress = vec![
            event(
                "tool_started",
                serde_json::json!({
                    "item_id": "a",
                    "tool": "command",
                    "details": {"command": "rg 卡片 --files"}
                }),
            ),
            event(
                "tool_finished",
                serde_json::json!({"item_id": "a", "tool": "command", "status": "completed"}),
            ),
            event(
                "tool_started",
                serde_json::json!({
                    "item_id": "b",
                    "tool": "command",
                    "details": {"command": "sed -n 1,120p 卡片.md"}
                }),
            ),
        ];
        let html = render_question_tools(&progress);
        assert_eq!(html.matches("watch-tool-history").count(), 1, "{html}");
        assert!(html.contains("watch-tool-running"), "{html}");
        assert!(
            html.contains(r#"<span class="watch-tool-command">sed -n 1,120p 卡片.md</span>"#),
            "{html}"
        );
        assert_eq!(html.matches("watch-tool-item").count(), 2, "{html}");
    }

    #[test]
    fn question_ai_shows_only_stop_while_generating() {
        use crate::domain::question_bank::{AiReviewMessage, AiReviewState};
        let review = AiReviewState {
            question_id: "q".into(),
            status: "running".into(),
            error: None,
            messages: vec![AiReviewMessage {
                id: 1,
                role: "user".into(),
                content: "请解答".into(),
                created_at: 0,
            }],
        };
        let mut body = String::new();
        append_question_ai(&mut body, "module", "q", "csrf", Some(&review), true);
        assert!(
            body.contains(r#"<button type="submit" id="watch-ai-send" hidden>发送追问</button>"#),
            "{body}"
        );
        assert!(
            body.contains(r#"<button type="button" id="watch-ai-stop">停止</button>"#),
            "{body}"
        );
        assert!(
            body.contains(r#"<button type="button" id="watch-ai-delete" hidden>删除</button>"#),
            "{body}"
        );
    }

    #[test]
    fn completed_question_ai_keeps_tools_before_the_answer() {
        use crate::adapters::outbound::question_bank_ai::AiReviewStreamEventV1;
        use crate::domain::question_bank::{AiReviewMessage, AiReviewState};
        let review = AiReviewState {
            question_id: "q".into(),
            status: "complete".into(),
            error: None,
            messages: vec![
                AiReviewMessage {
                    id: 1,
                    role: "user".into(),
                    content: "请解答".into(),
                    created_at: 0,
                },
                AiReviewMessage {
                    id: 2,
                    role: "assistant".into(),
                    content: "答案 D。".into(),
                    created_at: 1,
                },
            ],
        };
        let progress = vec![AiReviewStreamEventV1 {
            version: 1,
            run_id: "run".into(),
            seq: 1,
            kind: "tool_started".into(),
            timestamp_ms: 0,
            payload: serde_json::json!({
                "item_id": "a",
                "tool": "command",
                "details": {"command": "rg 卡片 --files"}
            }),
        }];
        let event = render_question_ai_state(Some(&review), &progress, "", None);
        let question = event.html.find("请解答").expect("question text");
        let tools = event.html.find("watch-tool-history").expect("tool history");
        let answer = event.html.find("答案 D。").expect("answer text");
        assert!(question < tools && tools < answer, "{}", event.html);
        assert!(event.html.contains("rg 卡片 --files"), "{}", event.html);
    }

    #[test]
    fn question_ai_state_renders_saved_messages_without_live_tools() {
        use crate::domain::question_bank::{AiReviewMessage, AiReviewState};
        let review = AiReviewState {
            question_id: "q".into(),
            status: "complete".into(),
            error: None,
            messages: vec![
                AiReviewMessage {
                    id: 1,
                    role: "user".into(),
                    content: "请解答".into(),
                    created_at: 0,
                },
                AiReviewMessage {
                    id: 2,
                    role: "assistant".into(),
                    content: "答案 D。".into(),
                    created_at: 0,
                },
            ],
        };
        let event = render_question_ai_state(Some(&review), &[], "", None);
        assert!(event.has_messages);
        assert_eq!(event.status, "complete");
        assert!(event.html.contains("答案 D。"), "{}", event.html);
        assert!(!event.html.contains("watch-ai-empty"), "{}", event.html);
    }

    #[test]
    fn ai_state_shows_thinking_and_escapes_errors() {
        use crate::domain::ai_practice::AiPracticeAgentState;
        let state = AiPracticeAgentState {
            status: "running".into(),
            messages: Vec::new(),
            partial: String::new(),
            error: Some("<script>alert(1)</script>".into()),
        };
        let html = render_ai_state(&state);
        assert!(html.contains("正在思考…"), "{html}");
        assert!(html.contains("watch-ai-error"), "{html}");
        assert!(!html.contains("<script>"), "{html}");
    }

    #[test]
    fn question_options_mark_correct_and_selected_wrong_choices() {
        let html = render_question_options(
            "- A. 错误项\n- B. 正确项\n- C. 干扰项\n- D. 其他项",
            &["B".into()],
            &["D".into()],
        )
        .expect("options");
        assert!(
            html.contains(r#"<li class="watch-option watch-option-wrong">"#),
            "{html}"
        );
        assert!(
            html.contains(r#"<li class="watch-option watch-option-correct">"#),
            "{html}"
        );
        assert_eq!(html.matches("watch-option-correct").count(), 1, "{html}");
        assert_eq!(html.matches("watch-option-wrong").count(), 1, "{html}");
    }

    #[test]
    fn ai_options_mark_only_the_correct_choice() {
        let options = vec![
            serde_json::json!("甲"),
            serde_json::json!("乙"),
            serde_json::json!("丙"),
            serde_json::json!("丁"),
        ];
        let html = render_ai_options(&options, Some(2));
        assert_eq!(html.matches("watch-option-correct").count(), 1, "{html}");
        assert_eq!(html.matches("watch-option-wrong").count(), 0, "{html}");
        assert!(html.contains("C</span>丙"), "{html}");
    }
}
