use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum TrailingEllipsis {
    #[default]
    Period,
    Strip,
    Keep,
}

impl TrailingEllipsis {
    pub fn from_str_lossy(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "strip" => Self::Strip,
            "keep" => Self::Keep,
            _ => Self::Period,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReplacementRule {
    pub from: String,
    pub to: String,
    #[serde(default)]
    pub case_sensitive: bool,
}

/// Apply deterministic verbatim replacement rules sequentially.
pub fn apply_replacements(text: &str, rules: &[ReplacementRule]) -> String {
    let mut out = text.to_string();
    for rule in rules {
        if rule.from.is_empty() {
            continue;
        }
        if rule.case_sensitive {
            out = out.replace(&rule.from, &rule.to);
        } else {
            out = replace_case_insensitive(&out, &rule.from, &rule.to);
        }
    }
    out
}

fn replace_case_insensitive(haystack: &str, needle: &str, replacement: &str) -> String {
    let needle_lower = needle.to_lowercase();
    if needle_lower.is_empty() {
        return haystack.to_string();
    }
    let mut result = String::with_capacity(haystack.len());
    let mut rest = haystack;
    while !rest.is_empty() {
        // Match on character boundaries using lowercase folding slice checks.
        if let Some(byte_len) = starts_with_ignore_case(rest, &needle_lower) {
            result.push_str(replacement);
            rest = &rest[byte_len..];
        } else {
            let ch = rest.chars().next().unwrap();
            result.push(ch);
            rest = &rest[ch.len_utf8()..];
        }
    }
    result
}

fn starts_with_ignore_case(s: &str, needle_lower: &str) -> Option<usize> {
    let mut s_chars = s.char_indices();
    let mut n_iter = needle_lower.chars();
    let mut consumed = 0usize;
    while let Some(nc) = n_iter.next() {
        let (idx, sc) = s_chars.next()?;
        let mut sc_lower = sc.to_lowercase();
        let first = sc_lower.next()?;
        if first != nc {
            return None;
        }
        // Handle multi-char lowercase expansions conservatively.
        for extra in sc_lower {
            if n_iter.next()? != extra {
                return None;
            }
        }
        consumed = idx + sc.len_utf8();
    }
    Some(consumed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apply_replacements_case_modes() {
        let rules = vec![
            ReplacementRule {
                from: "tiny quill".to_string(),
                to: "TinyQuill".to_string(),
                case_sensitive: false,
            },
            ReplacementRule {
                from: "API".to_string(),
                to: "REST API".to_string(),
                case_sensitive: true,
            },
        ];
        assert_eq!(
            apply_replacements("Tiny quill has an API and an api.", &rules),
            "TinyQuill has an REST API and an api."
        );
    }

    #[test]
    fn trailing_ellipsis_from_str_lossy_parses_all_variants() {
        assert_eq!(TrailingEllipsis::from_str_lossy("period"), TrailingEllipsis::Period);
        assert_eq!(TrailingEllipsis::from_str_lossy("STRIP"), TrailingEllipsis::Strip);
        assert_eq!(TrailingEllipsis::from_str_lossy(" keep "), TrailingEllipsis::Keep);
        assert_eq!(TrailingEllipsis::from_str_lossy("unknown"), TrailingEllipsis::Period);
    }
}
