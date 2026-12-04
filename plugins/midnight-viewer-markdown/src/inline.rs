//! Inline constructs the parser leaves as text: GitHub's extended autolinks
//! and the inert inline HTML subset. This module has no I/O capability.
//!
//! Inline HTML is never executed or fetched. A small allowlist of formatting
//! tags becomes styles or a line break, `<a href>` and `<img>` become link
//! metadata like their Markdown forms, layout-only tags and comments are
//! hidden, and every other tag stays literal, inert text.
use crate::markdown::link_target;
use midnight_plugin_sdk::api::{document::*, viewer::*};
use std::ops::Range;

/// What one inline HTML tag means for the displayed text.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Html {
    /// `<br>`: a hard line break.
    Break,
    /// Opens (`true`) or closes a style.
    Style(Style, bool),
    /// `<a href>` opens a link; `None` for an anchor without a usable target.
    LinkOpen(Option<String>),
    LinkClose,
    /// `<img>`: its alternative text and its source as a link target.
    Image {
        alt: String,
        target: Option<String>,
    },
    /// Layout-only markup and comments: nothing is displayed.
    Hidden,
    /// Anything else stays literal text.
    Literal,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Style {
    Strong,
    Emphasis,
    Strike,
    Underline,
    Code,
}

/// Tags whose markup is hidden while their content is shown as ordinary text.
const TRANSPARENT: &[&str] = &[
    "abbr",
    "bdi",
    "big",
    "center",
    "data",
    "details",
    "div",
    "figcaption",
    "figure",
    "font",
    "mark",
    "nobr",
    "p",
    "picture",
    "q",
    "small",
    "source",
    "span",
    "sub",
    "summary",
    "sup",
    "time",
    "wbr",
];

/// Interpret one inline HTML event (a single tag, comment or declaration).
pub(crate) fn html(raw: &str) -> Html {
    if raw.starts_with("<!--") {
        return Html::Hidden;
    }
    let Some(body) = raw
        .strip_prefix('<')
        .and_then(|rest| rest.strip_suffix('>'))
    else {
        return Html::Literal;
    };
    let (closing, body) = match body.strip_prefix('/') {
        Some(rest) => (true, rest),
        None => (false, body),
    };
    let length = body
        .bytes()
        .take_while(|byte| byte.is_ascii_alphanumeric() || *byte == b'-')
        .count();
    if length == 0 || !body.as_bytes()[0].is_ascii_alphabetic() {
        return Html::Literal;
    }
    let name = body[..length].to_ascii_lowercase();
    let attributes = &body[length..];
    let style = |style| Html::Style(style, !closing);
    match name.as_str() {
        "br" if !closing => Html::Break,
        "b" | "strong" => style(Style::Strong),
        "i" | "em" | "cite" | "dfn" | "var" => style(Style::Emphasis),
        "s" | "del" | "strike" => style(Style::Strike),
        "u" | "ins" => style(Style::Underline),
        "code" | "kbd" | "samp" | "tt" => style(Style::Code),
        "a" if closing => Html::LinkClose,
        "a" => Html::LinkOpen(
            attribute(attributes, "href")
                .map(|href| decode_entities(&href))
                .filter(|href| link_target(href)),
        ),
        "img" if !closing => Html::Image {
            alt: attribute(attributes, "alt")
                .map(|alt| decode_entities(&alt))
                .unwrap_or_default(),
            target: attribute(attributes, "src")
                .map(|src| decode_entities(&src))
                .filter(|src| link_target(src)),
        },
        name if TRANSPARENT.contains(&name) => Html::Hidden,
        _ => Html::Literal,
    }
}

/// The value of attribute `name` in a tag's attribute text: quoted with `"` or
/// `'`, or unquoted up to whitespace.
pub(crate) fn attribute(attributes: &str, name: &str) -> Option<String> {
    let bytes = attributes.as_bytes();
    let mut at = 0;
    while at < bytes.len() {
        while at < bytes.len() && (bytes[at].is_ascii_whitespace() || bytes[at] == b'/') {
            at += 1;
        }
        let start = at;
        while at < bytes.len() && !matches!(bytes[at], b'=' | b'>' | b'/') {
            if bytes[at].is_ascii_whitespace() {
                break;
            }
            at += 1;
        }
        let key = &attributes[start..at];
        while at < bytes.len() && bytes[at].is_ascii_whitespace() {
            at += 1;
        }
        let mut value = None;
        if bytes.get(at) == Some(&b'=') {
            at += 1;
            while at < bytes.len() && bytes[at].is_ascii_whitespace() {
                at += 1;
            }
            match bytes.get(at) {
                Some(&quote @ (b'"' | b'\'')) => {
                    let end = attributes[at + 1..].find(char::from(quote))? + at + 1;
                    value = Some(&attributes[at + 1..end]);
                    at = end + 1;
                }
                Some(_) => {
                    let end = attributes[at..]
                        .find(|ch: char| ch.is_ascii_whitespace())
                        .map_or(attributes.len(), |end| at + end);
                    value = Some(&attributes[at..end]);
                    at = end;
                }
                None => {}
            }
        }
        if key.eq_ignore_ascii_case(name) {
            return value.map(str::to_owned);
        }
        if at == start {
            at += 1;
        }
    }
    None
}

/// The HTML character references an attribute value commonly holds.
fn decode_entities(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut rest = value;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let Some(end) = rest[..rest.len().min(12)].find(';') else {
            out.push('&');
            rest = &rest[1..];
            continue;
        };
        let name = &rest[1..end];
        let decoded = match name {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            _ => name
                .strip_prefix("#x")
                .or_else(|| name.strip_prefix("#X"))
                .and_then(|hex| u32::from_str_radix(hex, 16).ok())
                .or_else(|| name.strip_prefix('#').and_then(|dec| dec.parse().ok()))
                .and_then(char::from_u32),
        };
        match decoded {
            Some(ch) => {
                out.push(ch);
                rest = &rest[end + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// The text after which an extended autolink may start: the start of the
/// text, whitespace, or one of `*`, `_`, `~` and `(`.
fn may_precede(text: &str, at: usize) -> bool {
    text[..at]
        .chars()
        .next_back()
        .is_none_or(|ch| ch.is_whitespace() || matches!(ch, '*' | '_' | '~' | '('))
}

/// A GFM valid domain at the start of `text`: segments of alphanumerics,
/// `_` and `-` separated by periods, at least one period, no `_` in the last
/// two segments. Returns its length.
fn domain(text: &str) -> Option<usize> {
    let length = text
        .find(|ch: char| !(ch.is_alphanumeric() || matches!(ch, '_' | '-' | '.')))
        .unwrap_or(text.len());
    let domain = &text[..length];
    // A trailing period ends the sentence, not the domain.
    let domain = domain.trim_end_matches('.');
    let segments: Vec<&str> = domain.split('.').collect();
    if segments.len() < 2 || segments.iter().any(|segment| segment.is_empty()) {
        return None;
    }
    if segments[segments.len() - 2..]
        .iter()
        .any(|segment| segment.contains('_'))
    {
        return None;
    }
    Some(domain.len())
}

/// GFM extended autolink path validation: the link runs to whitespace or `<`,
/// then loses trailing punctuation, unbalanced closing parentheses and a
/// trailing entity-like reference.
fn trim_path(link: &str) -> usize {
    let mut end = link
        .find(|ch: char| ch.is_whitespace() || ch == '<')
        .unwrap_or(link.len());
    loop {
        let current = &link[..end];
        let Some(last) = current.chars().next_back() else {
            return 0;
        };
        if matches!(
            last,
            '?' | '!' | '.' | ',' | ':' | '*' | '_' | '~' | '\'' | '"'
        ) {
            end -= 1;
        } else if last == ')' {
            let open = current.matches('(').count();
            let close = current.matches(')').count();
            if close > open {
                end -= 1;
            } else {
                return end;
            }
        } else if last == ';' {
            let body = &current[..current.len() - 1];
            let name = body
                .rfind('&')
                .filter(|&amp| body[amp + 1..].chars().all(|ch| ch.is_ascii_alphanumeric()));
            match name {
                Some(amp) if amp + 1 < body.len() => end = amp,
                _ => return end,
            }
        } else {
            return end;
        }
    }
}

/// An email autolink's address at `text`: local part, `@`, a domain with a
/// period whose last character is neither `-` nor `_`.
fn email(text: &str, at: usize) -> Option<Range<usize>> {
    let local_start = text[..at]
        .char_indices()
        .rev()
        .take_while(|(_, ch)| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-' | '_' | '+'))
        .last()?
        .0;
    if !may_precede(text, local_start) {
        return None;
    }
    let after = &text[at + 1..];
    let length = after
        .find(|ch: char| !(ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-' | '_')))
        .unwrap_or(after.len());
    let domain = after[..length].trim_end_matches('.');
    if !domain.contains('.') || domain.ends_with(['-', '_']) || domain.starts_with('.') {
        return None;
    }
    Some(local_start..at + 1 + domain.len())
}

/// Every extended autolink in `text` with its target, ascending and disjoint.
pub(crate) fn autolinks(text: &str) -> Vec<(Range<usize>, String)> {
    let mut found = Vec::new();
    let mut at = 0;
    while at < text.len() {
        let rest = &text[at..];
        let Some(offset) = rest.find(['h', 'w', 'm', '@']) else {
            break;
        };
        let start = at + offset;
        let tail = &text[start..];
        let mut next = start + 1;
        let scheme = ["https://", "http://", "www.", "mailto:"]
            .into_iter()
            .find(|scheme| {
                tail.get(..scheme.len())
                    .is_some_and(|prefix| prefix.eq_ignore_ascii_case(scheme))
            });
        if let Some(scheme) = scheme
            && may_precede(text, start)
        {
            let host = &tail[if scheme == "www." { 0 } else { scheme.len() }..];
            if scheme == "mailto:" {
                if let Some(at_sign) = host.find('@')
                    && let Some(range) = email(host, at_sign)
                    && range.start == 0
                {
                    let end = start + scheme.len() + range.end;
                    found.push((start..end, text[start..end].to_owned()));
                    next = end;
                }
            } else if domain(host).is_some() {
                let end = start + trim_path(tail);
                if end > start + scheme.len() {
                    let link = &text[start..end];
                    let target = if scheme == "www." {
                        format!("http://{link}")
                    } else {
                        link.to_owned()
                    };
                    found.push((start..end, target));
                    next = end;
                }
            }
        } else if tail.starts_with('@')
            && let Some(range) = email(text, start)
            && range.start >= found.last().map_or(0, |(last, _)| last.end)
        {
            found.push((range.clone(), format!("mailto:{}", &text[range.clone()])));
            next = range.end;
        }
        at = next;
        while !text.is_char_boundary(at) {
            at += 1;
        }
    }
    found.retain(|(_, target)| link_target(target));
    found
}

/// Add extended autolinks to a finished text block: only in text that is not
/// code and not already a link.
pub(crate) fn link_block(block: &mut Block) {
    if block.kind == BLOCK_CODE || block.kind == BLOCK_RULE {
        return;
    }
    let text = &block.text.text;
    if !text.contains(['.', '@']) {
        return;
    }
    let found = autolinks(text);
    if found.is_empty() {
        return;
    }
    let mut added = false;
    for (range, target) in found {
        let (start, end) = (range.start as u32, range.end as u32);
        let taken = block
            .links
            .iter()
            .any(|link| link.start < end && start < link.end);
        let code = block
            .text
            .spans
            .iter()
            .any(|span| span.role == STYLE_CODE && span.start < end && start < span.end);
        if taken || code {
            continue;
        }
        block.links.push(Link { start, end, target });
        paint(&mut block.text.spans, start..end, STYLE_LINK);
        added = true;
    }
    if added {
        block.links.sort_by_key(|link| link.start);
    }
}

/// Give `range` the role `role`, keeping each covered span's style flags and
/// splitting spans at its edges. Spans stay ascending and disjoint.
fn paint(spans: &mut Vec<Span>, range: Range<u32>, role: u16) {
    let mut out = Vec::with_capacity(spans.len() + 2);
    let mut cursor = range.start;
    for span in spans.drain(..) {
        if span.end <= range.start || span.start >= range.end {
            if span.start >= range.end && cursor < range.end {
                out.push(Span {
                    start: cursor,
                    end: range.end,
                    role,
                    flags: 0,
                });
                cursor = range.end;
            }
            out.push(span);
            continue;
        }
        if span.start < range.start {
            out.push(Span {
                end: range.start,
                ..span.clone()
            });
        }
        let left = span.start.max(range.start);
        if cursor < left {
            out.push(Span {
                start: cursor,
                end: left,
                role,
                flags: 0,
            });
        }
        let right = span.end.min(range.end);
        out.push(Span {
            start: left,
            end: right,
            role,
            flags: span.flags,
        });
        cursor = right;
        if span.end > range.end {
            out.push(Span {
                start: range.end,
                ..span
            });
        }
    }
    if cursor < range.end {
        out.push(Span {
            start: cursor,
            end: range.end,
            role,
            flags: 0,
        });
    }
    *spans = out;
}

#[cfg(test)]
#[path = "inline_tests.rs"]
mod tests;
