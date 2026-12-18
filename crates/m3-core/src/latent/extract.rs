use std::collections::HashSet;

use super::chunking::slice_chars;
use super::{ExtractedFiling, ExtractedSection, MAX_FALLBACK_BODY_CHARS, MAX_SECTION_CHARS};

/// Strips SEC HTML / inline XBRL markup into clean paragraph-preserved plain text.
pub fn strip_html_to_text(raw: &str) -> String {
    let primary = extract_primary_sec_document(raw);
    let mut out = String::with_capacity((primary.len() / 2).min(512 * 1024));
    let bytes = primary.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;

    while i < len {
        let b = bytes[i];
        if b == b'<' {
            let Some(rel_end) = primary[i..].find('>') else {
                // Unclosed '<' at end: emit remaining text literally and stop.
                out.push_str(&primary[i..]);
                break;
            };
            let tag_content = &primary[i + 1..i + rel_end];
            let tag_name = extract_tag_name(tag_content);
            if matches!(
                tag_name.as_str(),
                "script" | "style" | "head" | "noscript" | "ix:header" | "ix:hidden"
            ) && !tag_content.trim_start().starts_with('/')
                && !tag_content.trim_end().ends_with('/')
            {
                let close_needle = format!("</{tag_name}");
                if let Some(close_pos) =
                    find_ascii_case_insensitive(&primary[i + rel_end + 1..], &close_needle)
                {
                    let after_close_start = i + rel_end + 1 + close_pos;
                    if let Some(close_gt) = primary[after_close_start..].find('>') {
                        i = after_close_start + close_gt + 1;
                        continue;
                    }
                }
            }

            if is_paragraph_break_tag(&tag_name) {
                out.push_str("\n\n");
            } else if is_line_break_tag(&tag_name) {
                out.push('\n');
            } else if is_cell_break_tag(&tag_name) {
                out.push(' ');
            }
            i += rel_end + 1;
        } else if b == b'&' {
            if let Some((decoded, consumed)) = decode_html_entity(&primary[i..]) {
                out.push_str(&decoded);
                i += consumed;
            } else {
                out.push('&');
                i += 1;
            }
        } else {
            let ch_len = utf8_char_len(b);
            let end = (i + ch_len).min(len);
            if let Some(slice) = primary.get(i..end) {
                out.push_str(slice);
                i = end;
            } else {
                i += 1;
            }
        }
    }

    normalize_plain_text(&out)
}

fn extract_primary_sec_document(raw: &str) -> &str {
    let Some(doc_start) = find_ascii_case_insensitive(raw, "<DOCUMENT>") else {
        return raw;
    };
    let slice = &raw[doc_start..];
    let text_start = find_ascii_case_insensitive(slice, "<TEXT>").map(|p| p + 6);
    let text_end = find_ascii_case_insensitive(slice, "</TEXT>");
    match (text_start, text_end) {
        (Some(s), Some(e)) if s < e => &slice[s..e],
        (Some(s), None) => &slice[s..],
        _ => raw,
    }
}

fn extract_tag_name(tag_inner: &str) -> String {
    let trimmed = tag_inner.trim_start();
    let stripped = trimmed.strip_prefix('/').unwrap_or(trimmed).trim_start();
    stripped
        .split(|c: char| c.is_ascii_whitespace() || c == '/' || c == '>')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase()
}

fn is_paragraph_break_tag(tag: &str) -> bool {
    matches!(
        tag,
        "p" | "div"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "section"
            | "article"
            | "blockquote"
            | "hr"
    )
}

fn is_line_break_tag(tag: &str) -> bool {
    matches!(tag, "br" | "tr" | "li" | "dt" | "dd" | "table")
}

fn is_cell_break_tag(tag: &str) -> bool {
    matches!(tag, "td" | "th" | "span")
}

fn utf8_char_len(first_byte: u8) -> usize {
    if first_byte < 0x80 {
        1
    } else if first_byte & 0xE0 == 0xC0 {
        2
    } else if first_byte & 0xF0 == 0xE0 {
        3
    } else if first_byte & 0xF8 == 0xF0 {
        4
    } else {
        1
    }
}

fn find_ascii_case_insensitive(haystack: &str, needle: &str) -> Option<usize> {
    if needle.is_empty() {
        return Some(0);
    }
    let h = haystack.as_bytes();
    let n = needle.as_bytes();
    if n.len() > h.len() {
        return None;
    }
    for pos in 0..=h.len() - n.len() {
        if h[pos..pos + n.len()].eq_ignore_ascii_case(n) {
            return Some(pos);
        }
    }
    None
}

fn decode_html_entity(input: &str) -> Option<(String, usize)> {
    let semi = input[..input.len().min(12)].find(';')?;
    let entity = &input[1..semi];
    let decoded = match entity {
        "amp" => "&".to_owned(),
        "lt" => "<".to_owned(),
        "gt" => ">".to_owned(),
        "quot" => "\"".to_owned(),
        "apos" => "'".to_owned(),
        "nbsp" => " ".to_owned(),
        "ndash" => "-".to_owned(),
        "mdash" => " - ".to_owned(),
        "rsquo" | "lsquo" => "'".to_owned(),
        "rdquo" | "ldquo" => "\"".to_owned(),
        "bull" => "*".to_owned(),
        "hellip" => "...".to_owned(),
        _ if entity.starts_with("#x") || entity.starts_with("#X") => {
            let code = u32::from_str_radix(&entity[2..], 16).ok()?;
            let ch = decode_numeric_char(code)?;
            ch.to_string()
        }
        _ if entity.starts_with('#') => {
            let code = entity[1..].parse::<u32>().ok()?;
            let ch = decode_numeric_char(code)?;
            ch.to_string()
        }
        _ => return None,
    };
    Some((decoded, semi + 1))
}

fn decode_numeric_char(code: u32) -> Option<char> {
    match code {
        160 => Some(' '),
        8211 | 8212 => Some('-'),
        8216 | 8217 => Some('\''),
        8220 | 8221 => Some('"'),
        _ => char::from_u32(code),
    }
}

fn normalize_plain_text(raw: &str) -> String {
    let mut lines: Vec<String> = Vec::new();
    let mut blank_run = 0usize;

    for raw_line in raw.lines() {
        let mut collapsed = String::with_capacity(raw_line.len());
        let mut prev_space = false;
        for ch in raw_line.chars() {
            let mapped = if ch == '\u{00a0}' || ch == '\t' {
                ' '
            } else {
                ch
            };
            if mapped == ' ' {
                if !prev_space && !collapsed.is_empty() {
                    collapsed.push(' ');
                    prev_space = true;
                }
            } else if !mapped.is_control() {
                collapsed.push(mapped);
                prev_space = false;
            }
        }
        let trimmed = collapsed.trim().to_owned();
        if trimmed.is_empty() {
            blank_run += 1;
            if blank_run == 1 && !lines.is_empty() {
                lines.push(String::new());
            }
        } else {
            blank_run = 0;
            lines.push(trimmed);
        }
    }

    while lines.last().is_some_and(String::is_empty) {
        lines.pop();
    }
    lines.join("\n")
}

/// Extracts structured sections (`10-K` `item_1`/`item_1a`/`item_7`, `8-K` `item_8k` + codes)
/// from raw SEC HTML or plain text.
pub fn extract_sec_sections(form: &str, raw_html_or_text: &str) -> ExtractedFiling {
    let plain_text = strip_html_to_text(raw_html_or_text);
    let upper_form = form.trim().to_ascii_uppercase();
    if upper_form.starts_with("10-K") {
        extract_10k_sections(plain_text)
    } else if upper_form.starts_with("8-K") {
        extract_8k_sections(plain_text)
    } else {
        let item_codes = extract_8k_item_codes(&plain_text);
        let sections = if plain_text.trim().is_empty() {
            Vec::new()
        } else {
            vec![ExtractedSection {
                section: "body".to_owned(),
                title: if upper_form.is_empty() {
                    "Document Body".to_owned()
                } else {
                    format!("{upper_form} Body")
                },
                text: slice_chars(&plain_text, 0, MAX_FALLBACK_BODY_CHARS).to_owned(),
            }]
        };
        ExtractedFiling {
            plain_text,
            sections,
            item_codes,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TenKMarker {
    Item1,
    Item1A,
    Item1B,
    Item1C,
    Item2,
    Item7,
    Item7A,
    Item8,
}

#[derive(Debug, Clone)]
struct HeadingMatch {
    marker: TenKMarker,
    byte_offset: usize,
    looks_like_toc: bool,
}

fn extract_10k_sections(plain_text: String) -> ExtractedFiling {
    let matches = scan_10k_headings(&plain_text);
    let targets = [
        (
            TenKMarker::Item1,
            "item_1",
            "Item 1. Business",
            &[
                TenKMarker::Item1A,
                TenKMarker::Item1B,
                TenKMarker::Item1C,
                TenKMarker::Item2,
            ][..],
        ),
        (
            TenKMarker::Item1A,
            "item_1a",
            "Item 1A. Risk Factors",
            &[TenKMarker::Item1B, TenKMarker::Item1C, TenKMarker::Item2][..],
        ),
        (
            TenKMarker::Item7,
            "item_7",
            "Item 7. MD&A",
            &[TenKMarker::Item7A, TenKMarker::Item8][..],
        ),
    ];

    let mut sections = Vec::new();
    for (marker, section_key, title, end_markers) in targets {
        if let Some(body) = pick_best_10k_section(&plain_text, &matches, marker, end_markers) {
            sections.push(ExtractedSection {
                section: section_key.to_owned(),
                title: title.to_owned(),
                text: slice_chars(body, 0, MAX_SECTION_CHARS).to_owned(),
            });
        }
    }

    if sections.is_empty() && !plain_text.trim().is_empty() {
        let fallback_text = clean_fallback_body(&plain_text);
        if !fallback_text.is_empty() {
            sections.push(ExtractedSection {
                section: "body".to_owned(),
                title: "10-K Body".to_owned(),
                text: fallback_text,
            });
        }
    }

    ExtractedFiling {
        plain_text,
        sections,
        item_codes: Vec::new(),
    }
}

fn scan_10k_headings(text: &str) -> Vec<HeadingMatch> {
    let mut matches = Vec::new();
    let mut offset = 0usize;
    for line in text.split('\n') {
        let trimmed = line.trim();
        if !trimmed.is_empty()
            && trimmed.len() <= 160
            && let Some(marker) = detect_10k_heading_marker(trimmed)
        {
            let looks_like_toc = line_looks_like_toc_entry(trimmed);
            matches.push(HeadingMatch {
                marker,
                byte_offset: offset,
                looks_like_toc,
            });
        }
        offset += line.len() + 1;
    }
    matches
}

fn detect_10k_heading_marker(trimmed: &str) -> Option<TenKMarker> {
    let lower = trimmed.to_ascii_lowercase();
    let rest = lower.strip_prefix("item")?;
    let rest = rest.trim_start_matches(|c: char| c.is_ascii_whitespace() || c == '.');
    if let Some(after) = strip_item_token(rest, "1a") {
        if after_item_ok(after) {
            return Some(TenKMarker::Item1A);
        }
    } else if let Some(after) = strip_item_token(rest, "1b") {
        if after_item_ok(after) {
            return Some(TenKMarker::Item1B);
        }
    } else if let Some(after) = strip_item_token(rest, "1c") {
        if after_item_ok(after) {
            return Some(TenKMarker::Item1C);
        }
    } else if let Some(after) = strip_item_token(rest, "1") {
        if after_item_ok(after) {
            return Some(TenKMarker::Item1);
        }
    } else if let Some(after) = strip_item_token(rest, "2") {
        if after_item_ok(after) {
            return Some(TenKMarker::Item2);
        }
    } else if let Some(after) = strip_item_token(rest, "7a") {
        if after_item_ok(after) {
            return Some(TenKMarker::Item7A);
        }
    } else if let Some(after) = strip_item_token(rest, "7") {
        if after_item_ok(after) {
            return Some(TenKMarker::Item7);
        }
    } else if let Some(after) = strip_item_token(rest, "8")
        && after_item_ok(after)
    {
        return Some(TenKMarker::Item8);
    }
    None
}

fn strip_item_token<'a>(s: &'a str, code: &str) -> Option<&'a str> {
    let after = s.strip_prefix(code)?;
    match after.chars().next() {
        None => Some(after),
        Some(c) if c == '.' || c == ':' || c == '-' || c == '—' || c.is_ascii_whitespace() => {
            Some(after)
        }
        _ => None,
    }
}

fn after_item_ok(after: &str) -> bool {
    let cleaned = after.trim_start_matches(|c: char| {
        c == '.' || c == ':' || c == '-' || c == '—' || c.is_ascii_whitespace()
    });
    if cleaned.is_empty() {
        return true;
    }
    // Reject obvious inline references like "1.1" or "1 of this report".
    !cleaned.starts_with("of ") && !cleaned.starts_with("above") && !cleaned.starts_with("below")
}

fn line_looks_like_toc_entry(trimmed: &str) -> bool {
    if trimmed.contains("....") || trimmed.contains("…") {
        return true;
    }
    let Some(last_tok) = trimmed.split_whitespace().last() else {
        return false;
    };
    let clean_tok = last_tok.trim_matches(|c: char| c == '.' || c == ',');
    !clean_tok.is_empty()
        && clean_tok.len() <= 4
        && clean_tok.chars().all(|c| c.is_ascii_digit())
        && trimmed.split_whitespace().count() >= 3
}

fn pick_best_10k_section<'a>(
    text: &'a str,
    matches: &[HeadingMatch],
    target: TenKMarker,
    end_markers: &[TenKMarker],
) -> Option<&'a str> {
    let mut best_fallback: Option<&'a str> = None;

    for (idx, m) in matches.iter().enumerate() {
        if m.marker != target {
            continue;
        }
        let end_offset = matches[idx + 1..]
            .iter()
            .find(|next| end_markers.contains(&next.marker) && next.byte_offset > m.byte_offset)
            .map(|next| next.byte_offset)
            .unwrap_or(text.len());
        if end_offset <= m.byte_offset {
            continue;
        }
        let slice = text[m.byte_offset..end_offset].trim();
        let char_len = slice.chars().count();

        if !m.looks_like_toc && char_len >= 450 {
            return Some(slice);
        }
        if char_len >= 200
            && best_fallback
                .map(|b| b.chars().count() < char_len)
                .unwrap_or(true)
        {
            best_fallback = Some(slice);
        }
    }

    best_fallback
}

fn clean_fallback_body(plain_text: &str) -> String {
    let total_chars = plain_text.chars().count();
    let start_offset = if total_chars > 4_000 {
        // Skip cover page checkboxes when a filing lacks detectable Item headings.
        let mut bytes = 0usize;
        for (i, ch) in plain_text.char_indices().take(800) {
            bytes = i + ch.len_utf8();
        }
        bytes
    } else {
        0
    };
    slice_chars(&plain_text[start_offset..], 0, MAX_FALLBACK_BODY_CHARS)
        .trim()
        .to_owned()
}

pub fn extract_8k_item_codes(text: &str) -> Vec<String> {
    let mut codes = Vec::new();
    let mut seen = HashSet::new();
    let lower = text.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    let mut i = 0usize;

    while let Some(rel) = find_ascii_case_insensitive(&lower[i..], "item") {
        let pos = i + rel + 4;
        if pos > 4 && bytes[pos - 5].is_ascii_alphanumeric() {
            i = pos;
            continue;
        }
        let mut j = pos;
        while j < bytes.len() && (bytes[j] == b' ' || bytes[j] == b'\t' || bytes[j] == b'.') {
            j += 1;
        }
        if j < bytes.len() && bytes[j].is_ascii_digit() {
            let code_start = j;
            while j < bytes.len() && bytes[j].is_ascii_digit() {
                j += 1;
            }
            if j + 2 < bytes.len()
                && bytes[j] == b'.'
                && bytes[j + 1].is_ascii_digit()
                && bytes[j + 2].is_ascii_digit()
                && (j + 3 >= bytes.len() || !bytes[j + 3].is_ascii_digit())
            {
                let code = &lower[code_start..j + 3];
                if seen.insert(code.to_owned()) {
                    codes.push(code.to_owned());
                }
            }
        }
        i = pos;
    }
    codes
}

fn extract_8k_sections(plain_text: String) -> ExtractedFiling {
    let item_codes = extract_8k_item_codes(&plain_text);
    let mut sections = Vec::new();

    if !plain_text.trim().is_empty() {
        let start_byte = find_first_8k_item_offset(&plain_text).unwrap_or(0);
        let tail = &plain_text[start_byte..];
        let end_byte = find_8k_signature_offset(tail).unwrap_or(tail.len());
        let candidate = tail[..end_byte].trim();
        let body = if candidate.chars().count() >= 120 {
            slice_chars(candidate, 0, MAX_SECTION_CHARS).to_owned()
        } else {
            slice_chars(plain_text.trim(), 0, MAX_FALLBACK_BODY_CHARS).to_owned()
        };
        let title = if item_codes.is_empty() {
            "8-K Report".to_owned()
        } else {
            format!("8-K Items {}", item_codes.join(", "))
        };
        sections.push(ExtractedSection {
            section: "item_8k".to_owned(),
            title,
            text: body,
        });
    }

    ExtractedFiling {
        plain_text,
        sections,
        item_codes,
    }
}

fn find_first_8k_item_offset(text: &str) -> Option<usize> {
    let mut offset = 0usize;
    for line in text.split('\n') {
        let trimmed = line.trim();
        if !trimmed.is_empty() && !extract_8k_item_codes(trimmed).is_empty() {
            return Some(offset);
        }
        offset += line.len() + 1;
    }
    None
}

fn find_8k_signature_offset(text: &str) -> Option<usize> {
    let mut offset = 0usize;
    for line in text.split('\n') {
        let upper = line.trim().to_ascii_uppercase();
        if (upper == "SIGNATURE" || upper == "SIGNATURES") && offset >= 200 {
            return Some(offset);
        }
        offset += line.len() + 1;
    }
    None
}
