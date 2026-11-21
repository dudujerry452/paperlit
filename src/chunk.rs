//! Token-based chunking with page anchors.
//!
//! v1 chunks are ~400 tokens with 64 tokens of overlap (max 500), matching
//! REQUIREMENTS.md 8.6.  Page numbers come from MarkItDown's `## Page N`
//! markers, so a snippet can cite the page it came from.

use anyhow::{Context, Result};
use regex::Regex;
use std::sync::OnceLock;
use tokenizers::Tokenizer;

pub const CHUNK_TOKENS: usize = 400;
pub const CHUNK_OVERLAP: usize = 64;

#[derive(Debug, Clone)]
pub struct Chunk {
    pub ordinal: i64,
    pub page: Option<i64>,
    pub char_start: usize,
    pub char_end: usize,
    pub text: String,
}

fn page_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?m)^## Page ([0-9]+)\s*$").expect("page regex"))
}

fn page_markers(text: &str) -> Vec<(usize, i64)> {
    page_re()
        .captures_iter(text)
        .filter_map(|c| {
            let m = c.get(0)?;
            let page = c.get(1)?.as_str().parse::<i64>().ok()?;
            Some((m.end(), page))
        })
        .collect()
}

fn page_at(markers: &[(usize, i64)], offset: usize) -> Option<i64> {
    markers
        .iter()
        .take_while(|(end, _)| *end <= offset)
        .last()
        .map(|(_, page)| *page)
}

fn strip_markers(text: &str) -> String {
    page_re().replace_all(text, "").trim().to_string()
}

pub fn chunk_text(tokenizer: &Tokenizer, text: &str) -> Result<Vec<Chunk>> {
    let encoding = tokenizer
        .encode(text, false)
        .map_err(|e| anyhow::anyhow!("tokenize: {e}"))?;
    let ids = encoding.get_ids();
    let offsets = encoding.get_offsets();
    let n = ids.len();
    if n == 0 {
        return Ok(Vec::new());
    }
    let markers = page_markers(text);
    let step = CHUNK_TOKENS - CHUNK_OVERLAP;
    let mut chunks = Vec::new();
    let mut start = 0usize;
    let mut ordinal = 0i64;
    while start < n {
        let end = (start + CHUNK_TOKENS).min(n);
        // Avoid a final tiny window that only repeats the previous overlap.
        if start > 0 && end == n && end - start <= CHUNK_OVERLAP {
            break;
        }
        let char_start = offsets[start].0;
        let char_end = offsets[end - 1].1;
        let raw = text.get(char_start..char_end).with_context(|| {
            format!("chunk offsets {char_start}..{char_end} are not UTF-8 boundaries")
        })?;
        let chunk_text = strip_markers(raw);
        if !chunk_text.is_empty() {
            chunks.push(Chunk {
                ordinal,
                page: page_at(&markers, char_start),
                char_start,
                char_end,
                text: chunk_text,
            });
            ordinal += 1;
        }
        if end == n {
            break;
        }
        start += step;
    }
    Ok(chunks)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_at_uses_last_marker() {
        let markers = vec![(10, 1), (40, 2)];
        assert_eq!(page_at(&markers, 5), None);
        assert_eq!(page_at(&markers, 20), Some(1));
        assert_eq!(page_at(&markers, 50), Some(2));
    }

    #[test]
    fn strips_markers() {
        assert_eq!(strip_markers("## Page 3\n\nhello"), "hello");
    }
}
