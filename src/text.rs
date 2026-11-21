//! Text normalisation and small matching helpers.
//!
//! Everything here is deterministic and offline.  We intentionally keep the
//! normalisation simple: NFKC + lowercase + collapse non-alphanumeric runs.
//! CJK characters are kept as-is so Chinese aliases/titles remain searchable.

use std::collections::HashSet;

use unicode_normalization::char::is_combining_mark;
use unicode_normalization::UnicodeNormalization;

/// Normalise free text for exact comparison and tokenisation.
pub fn normalize(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut last_space = true;
    for ch in s.nfkc().flat_map(|c| c.to_lowercase()) {
        if ch.is_alphanumeric() || is_cjk(ch) {
            out.push(ch);
            last_space = false;
        } else if !last_space {
            out.push(' ');
            last_space = true;
        }
    }
    out.trim().to_string()
}

/// Split normalised text into tokens (already lowercase).
pub fn tokens(s: &str) -> Vec<String> {
    normalize(s)
        .split_whitespace()
        .map(ToOwned::to_owned)
        .collect()
}

pub fn is_cjk(ch: char) -> bool {
    matches!(
        ch as u32,
        0x3400..=0x4DBF
            | 0x4E00..=0x9FFF
            | 0xF900..=0xFAFF
            | 0x3040..=0x30FF
            | 0xAC00..=0xD7AF
    )
}

pub fn has_cjk(s: &str) -> bool {
    s.chars().any(is_cjk)
}

/// True when a line is mostly ASCII letters (used to pick the English title
/// under a Chinese translated title).
pub fn mostly_ascii(s: &str) -> bool {
    let mut ascii = 0usize;
    let mut other = 0usize;
    for ch in s.chars() {
        if ch.is_ascii_alphabetic() {
            ascii += 1;
        } else if is_cjk(ch) {
            other += 1;
        }
    }
    ascii >= 12 && ascii > other * 3
}

/// Normalise a DOI: lowercase, strip common resolver prefixes and trailing
/// punctuation.
pub fn normalize_doi(raw: &str) -> String {
    let mut s = raw.trim().to_lowercase();
    for prefix in [
        "https://doi.org/",
        "http://doi.org/",
        "https://dx.doi.org/",
        "http://dx.doi.org/",
        "doi:",
        "doi ",
    ] {
        if let Some(rest) = s.strip_prefix(prefix) {
            s = rest.to_string();
            break;
        }
    }
    s = s
        .trim_matches(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '<' | '>'))
        .to_string();
    while s
        .chars()
        .last()
        .is_some_and(|c| matches!(c, '.' | ',' | ';' | ':' | ']' | '}'))
    {
        s.pop();
    }
    while s.ends_with(')') && s.matches(')').count() > s.matches('(').count() {
        s.pop();
    }
    s
}

pub fn normalize_arxiv(raw: &str) -> String {
    let s = raw.trim().to_lowercase();
    let s = s
        .strip_prefix("arxiv:")
        .or_else(|| s.strip_prefix("https://arxiv.org/abs/"))
        .or_else(|| s.strip_prefix("http://arxiv.org/abs/"))
        .unwrap_or(&s);
    s.trim().trim_end_matches(['.', ',', ';', ':']).to_string()
}

/// Character trigrams of the normalised form, padded with spaces.
pub fn trigrams(s: &str) -> HashSet<String> {
    let n = normalize(s);
    let chars: Vec<char> = format!("  {n} ").chars().collect();
    let mut set = HashSet::new();
    if chars.len() < 3 {
        set.insert(chars.iter().collect());
        return set;
    }
    for w in chars.windows(3) {
        set.insert(w.iter().collect());
    }
    set
}

pub fn jaccard(a: &HashSet<String>, b: &HashSet<String>) -> f64 {
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    let inter = a.intersection(b).count() as f64;
    let union = a.union(b).count() as f64;
    inter / union
}

/// Token-set Jaccard (used for title matching).
pub fn token_jaccard(a: &str, b: &str) -> f64 {
    let sa: HashSet<String> = tokens(a).into_iter().collect();
    let sb: HashSet<String> = tokens(b).into_iter().collect();
    jaccard(&sa, &sb)
}

pub fn slugify(s: &str) -> String {
    let n = normalize(s);
    let mut out = String::new();
    for ch in n.chars() {
        if ch.is_alphanumeric() {
            out.push(ch);
        } else if !out.ends_with('-') {
            out.push('-');
        }
        if out.len() >= 48 {
            break;
        }
    }
    out.trim_matches('-').to_string()
}

/// Split a filename stem like `seyb24-unified-theory` into
/// (author, year, title slug).  Returns None when there is no `authorYY`
/// prefix.
pub fn parse_stem(stem: &str) -> Option<(String, i64, String)> {
    let parts: Vec<&str> = stem
        .split(['-', '_', ' '])
        .filter(|p| !p.is_empty())
        .collect();
    let first = parts.first()?;
    let (author, digits) = split_trailing_digits(first)?;
    if author.is_empty() || !author.chars().all(|c| c.is_alphabetic()) {
        return None;
    }
    let year = match digits.len() {
        2 => {
            let n: i64 = digits.parse().ok()?;
            if n < 30 {
                2000 + n
            } else {
                1900 + n
            }
        }
        4 => digits.parse().ok()?,
        _ => return None,
    };
    let title_slug = parts[1..].join(" ");
    if title_slug.is_empty() {
        return None;
    }
    Some((author.to_lowercase(), year, title_slug))
}

fn split_trailing_digits(s: &str) -> Option<(String, String)> {
    let idx = s.rfind(|c: char| !c.is_ascii_digit())?;
    let split = idx + s[idx..].chars().next()?.len_utf8();
    let (head, tail) = s.split_at(split);
    if tail.is_empty() || tail.len() > 4 {
        return None;
    }
    Some((head.to_string(), tail.to_string()))
}

pub fn ascii_fold(s: &str) -> String {
    s.nfd().filter(|c| !is_combining_mark(*c)).collect()
}

pub fn title_case(slug: &str) -> String {
    const SMALL: &[&str] = &[
        "a", "an", "the", "of", "for", "and", "in", "on", "to", "with", "from", "as", "via",
        "using", "based", "at", "by",
    ];
    const ACRONYMS: &[(&str, &str)] = &[
        ("gpis", "GPIS"),
        ("psr", "PSR"),
        ("gp", "GP"),
        ("fgf", "FGF"),
        ("hkt", "HKT"),
        ("lod", "LOD"),
        ("md", "MD"),
        ("pdf", "PDF"),
        ("gpu", "GPU"),
        ("sg", "SG"),
    ];
    let mut out: Vec<String> = Vec::new();
    for (i, word) in slug.split_whitespace().enumerate() {
        let lower = word.to_lowercase();
        if let Some((_, upper)) = ACRONYMS.iter().find(|(k, _)| *k == lower) {
            out.push((*upper).to_string());
        } else if i > 0 && SMALL.contains(&lower.as_str()) {
            out.push(lower);
        } else {
            let mut chars = word.chars();
            let mut w = String::new();
            if let Some(c) = chars.next() {
                w.extend(c.to_uppercase());
                w.push_str(chars.as_str());
            }
            out.push(w);
        }
    }
    out.join(" ")
}

/// Acronym of up to `max` significant title words (`guo2019fgf`).
pub fn acronym(title: &str, max: usize) -> String {
    const STOP: &[&str] = &[
        "a", "an", "the", "of", "for", "and", "in", "on", "to", "with", "from", "as", "via",
        "using", "based", "toward", "towards", "its", "their", "this", "that", "at", "by", "is",
        "are", "be", "we", "our",
    ];
    let mut out = String::new();
    for token in tokens(title) {
        if STOP.contains(&token.as_str()) || is_cjk(token.chars().next().unwrap_or(' ')) {
            continue;
        }
        if let Some(c) = token.chars().next() {
            out.push(c);
            if out.chars().count() >= max {
                break;
            }
        }
    }
    if out.is_empty() {
        out.push('x');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_case_and_punctuation() {
        assert_eq!(
            normalize("  Guo, 2019 — Fractional!"),
            "guo 2019 fractional"
        );
        assert_eq!(normalize("ＧＵＯ"), "guo");
    }

    #[test]
    fn keeps_cjk() {
        assert_eq!(normalize("分数 高斯场（FGF）"), "分数 高斯场 fgf");
    }

    #[test]
    fn parses_author_year_stem() {
        let (a, y, t) = parse_stem("guo19-fractional-gaussian-fields").unwrap();
        assert_eq!(a, "guo");
        assert_eq!(y, 2019);
        assert_eq!(t, "fractional gaussian fields");
        assert_eq!(parse_stem("donsplat"), None);
    }

    #[test]
    fn doi_cleanup() {
        assert_eq!(
            normalize_doi("https://doi.org/10.1145/3306346.3323031."),
            "10.1145/3306346.3323031"
        );
        assert_eq!(
            normalize_doi("10.1016/S0022-4073(03)00224-0"),
            "10.1016/s0022-4073(03)00224-0"
        );
    }

    #[test]
    fn ascii_fold_strips_diacritics() {
        assert_eq!(ascii_fold("Novák"), "Novak");
    }

    #[test]
    fn acronyms_skip_stop_words() {
        assert_eq!(
            acronym("Fractional Gaussian Fields for Modeling and Rendering", 4),
            "fgfm"
        );
    }

    #[test]
    fn similarity_is_symmetric() {
        let a = trigrams("fractional gaussian fields");
        let b = trigrams("fractional gaussian field");
        assert!(jaccard(&a, &b) > 0.7);
    }
}
