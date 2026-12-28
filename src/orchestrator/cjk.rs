//! Zero-dictionary CJK Bigram tokenizer for SQLite FTS5.
//!
//! Splits Han/Kana/Hangul runs into overlapping 2-character bigrams (plus single
//! characters when a run has length 1), while preserving ASCII words, numbers,
//! IPv4 addresses, version strings, and path segments intact.

pub fn is_cjk(c: char) -> bool {
    matches!(
        c as u32,
        0x4E00..=0x9FFF
            | 0x3400..=0x4DBF
            | 0x20000..=0x2A6DF
            | 0xF900..=0xFAFF
            | 0x3040..=0x30FF
            | 0xAC00..=0xD7AF
    )
}

/// Tokenize arbitrary text into space-separated tokens suitable for FTS5 indexing or querying.
pub fn cjk_tokenize(input: &str) -> String {
    let mut tokens: Vec<String> = Vec::new();
    let mut cjk_run: Vec<char> = Vec::new();
    let mut ascii_run = String::new();

    let flush_cjk = |run: &mut Vec<char>, out: &mut Vec<String>| {
        if run.is_empty() {
            return;
        }
        if run.len() == 1 {
            out.push(run[0].to_string());
        } else {
            for win in run.windows(2) {
                let mut s = String::with_capacity(8);
                s.push(win[0]);
                s.push(win[1]);
                out.push(s);
            }
        }
        run.clear();
    };

    let flush_ascii = |run: &mut String, out: &mut Vec<String>| {
        let trimmed = run.trim_matches(|c: char| c == '.' || c == '/' || c == '-' || c == '_');
        if !trimmed.is_empty() {
            let lower = trimmed.to_ascii_lowercase();
            out.push(lower.clone());
            // Also index sub-segments of paths / IPs / dotted tokens for flexible recall.
            if lower.contains('/') || lower.contains('.') || lower.contains(':') || lower.contains('-') || lower.contains('_') {
                for seg in lower.split(|c: char| matches!(c, '/' | '.' | ':' | '-' | '_')) {
                    if seg.len() >= 2 && seg != lower {
                        out.push(seg.to_string());
                    }
                }
            }
        }
        run.clear();
    };

    for ch in input.chars() {
        if is_cjk(ch) {
            flush_ascii(&mut ascii_run, &mut tokens);
            cjk_run.push(ch);
        } else if ch.is_ascii_alphanumeric() || matches!(ch, '.' | '/' | ':' | '-' | '_') {
            flush_cjk(&mut cjk_run, &mut tokens);
            ascii_run.push(ch);
        } else {
            flush_cjk(&mut cjk_run, &mut tokens);
            flush_ascii(&mut ascii_run, &mut tokens);
        }
    }
    flush_cjk(&mut cjk_run, &mut tokens);
    flush_ascii(&mut ascii_run, &mut tokens);

    tokens.join(" ")
}

/// Convert a user query into a safe FTS5 MATCH expression using CJK bigrams.
pub fn cjk_fts_query(query: &str) -> String {
    let raw = cjk_tokenize(query);
    let mut parts: Vec<String> = Vec::new();
    for tok in raw.split_whitespace() {
        let clean: String = tok
            .chars()
            .filter(|c| *c != '"' && *c != '\'' && *c != '*' && *c != '(' && *c != ')')
            .collect();
        if !clean.is_empty() {
            parts.push(format!("\"{clean}\""));
        }
    }
    parts.join(" OR ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokenizes_chinese_ip_and_paths() {
        let out = cjk_tokenize("黑暗物质 192.168.1.50 /share/Download/S01E01");
        assert!(out.contains("黑暗"));
        assert!(out.contains("暗物"));
        assert!(out.contains("物质"));
        assert!(out.contains("192.168.1.50"));
        assert!(out.contains("192"));
        assert!(out.contains("/share/download/s01e01") || out.contains("share/download/s01e01"));
        assert!(out.contains("s01e01"));
    }
}
