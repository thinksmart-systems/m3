use super::{TextChunk, sha256_hex};

/// Splits text into paragraph-aware overlapping chunks with per-chunk SHA-256 hashes.
pub fn chunk_text(
    section: &str,
    title: &str,
    text: &str,
    max_chars: usize,
    overlap_chars: usize,
) -> Vec<TextChunk> {
    let trimmed = text.trim();
    if trimmed.is_empty() || max_chars == 0 {
        return Vec::new();
    }
    let effective_overlap = overlap_chars.min(max_chars / 2);
    let paragraphs = split_paragraphs_bounded(trimmed, max_chars);

    let mut chunks = Vec::new();
    let mut current = String::new();

    for para in paragraphs {
        let sep_len = if current.is_empty() { 0 } else { 2 };
        if current.chars().count() + sep_len + para.chars().count() <= max_chars {
            if !current.is_empty() {
                current.push_str("\n\n");
            }
            current.push_str(&para);
            continue;
        }

        if !current.trim().is_empty() {
            push_text_chunk(&mut chunks, section, title, current.trim());
            let tail = trailing_word_overlap(current.trim(), effective_overlap);
            current = tail;
        }

        if current.is_empty() {
            current.push_str(&para);
        } else if current.chars().count() + 2 + para.chars().count() <= max_chars {
            current.push_str("\n\n");
            current.push_str(&para);
        } else {
            current.clear();
            current.push_str(&para);
        }
    }

    if !current.trim().is_empty() {
        push_text_chunk(&mut chunks, section, title, current.trim());
    }

    chunks
}

fn push_text_chunk(chunks: &mut Vec<TextChunk>, section: &str, title: &str, content: &str) {
    let sha = sha256_hex(content.as_bytes());
    chunks.push(TextChunk {
        chunk_index: chunks.len(),
        section: section.to_owned(),
        title: title.to_owned(),
        content: content.to_owned(),
        content_sha256: sha,
    });
}

fn split_paragraphs_bounded(text: &str, max_chars: usize) -> Vec<String> {
    let mut out = Vec::new();
    for raw_para in text.split("\n\n") {
        let p = raw_para.trim();
        if p.is_empty() {
            continue;
        }
        if p.chars().count() <= max_chars {
            out.push(p.to_owned());
            continue;
        }
        // Paragraph is too large: split on single lines, then words/chars cleanly.
        for sub_line in p.split('\n') {
            let sub = sub_line.trim();
            if sub.is_empty() {
                continue;
            }
            if sub.chars().count() <= max_chars {
                out.push(sub.to_owned());
            } else {
                split_long_segment(sub, max_chars, &mut out);
            }
        }
    }
    out
}

fn split_long_segment(segment: &str, max_chars: usize, out: &mut Vec<String>) {
    let mut rest = segment.trim();
    while !rest.is_empty() {
        if rest.chars().count() <= max_chars {
            out.push(rest.to_owned());
            break;
        }
        let hard_byte = char_boundary_after(rest, max_chars);
        let window = &rest[..hard_byte];
        let cut = window
            .rfind(". ")
            .filter(|&pos| pos >= hard_byte / 2)
            .map(|pos| pos + 1)
            .or_else(|| window.rfind(' ').filter(|&pos| pos >= hard_byte / 3))
            .unwrap_or(hard_byte);
        let piece = rest[..cut].trim();
        if !piece.is_empty() {
            out.push(piece.to_owned());
        }
        rest = rest[cut..].trim_start();
    }
}

fn trailing_word_overlap(text: &str, overlap_chars: usize) -> String {
    if overlap_chars == 0 || text.is_empty() {
        return String::new();
    }
    let total_chars = text.chars().count();
    if total_chars <= overlap_chars {
        return text.to_owned();
    }
    let start_byte = char_boundary_after(text, total_chars - overlap_chars);
    let tail = &text[start_byte..];
    if let Some(space_rel) = tail.find(char::is_whitespace)
        && space_rel + 1 < tail.len()
    {
        return tail[space_rel..].trim_start().to_owned();
    }
    tail.trim_start().to_owned()
}

pub(super) fn char_boundary_after(s: &str, max_chars: usize) -> usize {
    if max_chars == 0 {
        return 0;
    }
    for (count, (byte_idx, ch)) in s.char_indices().enumerate() {
        if count + 1 == max_chars {
            return byte_idx + ch.len_utf8();
        }
    }
    s.len()
}

pub(super) fn slice_chars(s: &str, start_chars: usize, max_chars: usize) -> &str {
    let start_byte = if start_chars == 0 {
        0
    } else {
        s.char_indices()
            .nth(start_chars)
            .map(|(b, _)| b)
            .unwrap_or(s.len())
    };
    let tail = &s[start_byte..];
    let end_rel = char_boundary_after(tail, max_chars);
    &tail[..end_rel]
}
