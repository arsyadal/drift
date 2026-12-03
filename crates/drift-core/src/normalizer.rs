use crate::config::DiffPolicy;
use std::collections::BTreeMap;

/// Conservatively normalizes SQL definitions for comparison.
///
/// Guarantees:
/// - Single-quoted string literals (`'...'`, with `''` escapes) are preserved verbatim.
/// - Bracketed identifiers (`[...]`) and double-quoted identifiers (`"..."`) are preserved verbatim.
/// - Line comments (`-- ...`) and block comments (`/* ... */`) are only stripped when `ignore_comments` is true.
/// - Whitespace is collapsed conservatively only when `ignore_whitespace` is true.
/// - Optional environment mappings are applied only outside string literals.
pub fn normalize_sql(
    sql: &str,
    policy: &DiffPolicy,
    mappings: &BTreeMap<String, String>,
) -> String {
    let normalized_newlines = sql.replace("\r\n", "\n").replace('\r', "\n");
    let chars: Vec<char> = normalized_newlines.chars().collect();
    let len = chars.len();
    let mut i = 0;
    let mut out = String::with_capacity(normalized_newlines.len());
    let mut pending_space = false;

    while i < len {
        let c = chars[i];

        // Single-quoted string literal: preserve verbatim
        if c == '\'' {
            if pending_space && !out.is_empty() {
                out.push(' ');
            }
            pending_space = false;
            out.push(c);
            i += 1;
            while i < len {
                out.push(chars[i]);
                if chars[i] == '\'' {
                    if i + 1 < len && chars[i + 1] == '\'' {
                        i += 1;
                        out.push(chars[i]);
                    } else {
                        i += 1;
                        break;
                    }
                }
                i += 1;
            }
            continue;
        }

        // Bracketed identifier [name]: preserve verbatim, apply mapping if exact match
        if c == '[' {
            if pending_space && !out.is_empty() {
                out.push(' ');
            }
            pending_space = false;
            let start = i;
            i += 1;
            while i < len && chars[i] != ']' {
                i += 1;
            }
            if i < len {
                i += 1;
            }
            let raw: String = chars[start..i].iter().collect();
            out.push_str(&apply_mappings_to_segment(&raw, mappings));
            continue;
        }

        // Double-quoted identifier "name": preserve verbatim, apply mapping if exact match
        if c == '"' {
            if pending_space && !out.is_empty() {
                out.push(' ');
            }
            pending_space = false;
            let start = i;
            i += 1;
            while i < len {
                if chars[i] == '"' {
                    i += 1;
                    break;
                }
                i += 1;
            }
            let raw: String = chars[start..i].iter().collect();
            out.push_str(&apply_mappings_to_segment(&raw, mappings));
            continue;
        }

        // Line comment --
        if c == '-' && i + 1 < len && chars[i + 1] == '-' {
            let start = i;
            i += 2;
            while i < len && chars[i] != '\n' {
                i += 1;
            }
            if !policy.ignore_comments {
                if pending_space && !out.is_empty() {
                    out.push(' ');
                }
                pending_space = false;
                let comment: String = chars[start..i].iter().collect();
                out.push_str(comment.trim_end());
            } else {
                pending_space = true;
            }
            continue;
        }

        // Block comment /* ... */
        if c == '/' && i + 1 < len && chars[i + 1] == '*' {
            let start = i;
            i += 2;
            while i + 1 < len && !(chars[i] == '*' && chars[i + 1] == '/') {
                i += 1;
            }
            if i + 1 < len {
                i += 2;
            } else {
                i = len;
            }
            if !policy.ignore_comments {
                if pending_space && !out.is_empty() {
                    out.push(' ');
                }
                pending_space = false;
                let comment: String = chars[start..i].iter().collect();
                out.push_str(&comment);
            } else {
                pending_space = true;
            }
            continue;
        }

        // Whitespace handling
        if c.is_whitespace() {
            if policy.ignore_whitespace {
                pending_space = true;
            } else {
                out.push(c);
            }
            i += 1;
            continue;
        }

        // Identifier / keyword token
        if c.is_alphanumeric() || c == '_' || c == '-' {
            if pending_space && !out.is_empty() {
                out.push(' ');
            }
            pending_space = false;
            let start = i;
            while i < len && (chars[i].is_alphanumeric() || chars[i] == '_' || chars[i] == '-') {
                i += 1;
            }
            let token: String = chars[start..i].iter().collect();
            out.push_str(&apply_mappings_to_segment(&token, mappings));
            continue;
        }

        // Any other punctuation/operator
        if pending_space && !out.is_empty() {
            out.push(' ');
        }
        pending_space = false;
        out.push(c);
        i += 1;
    }

    out.trim().to_string()
}

fn apply_mappings_to_segment(segment: &str, mappings: &BTreeMap<String, String>) -> String {
    if mappings.is_empty() {
        return segment.to_string();
    }
    let mut result = segment.to_string();
    for (from, to) in mappings {
        if result == *from {
            return to.clone();
        }
        if result == format!("[{from}]") {
            return format!("[{to}]");
        }
        if result == format!("\"{from}\"") {
            return format!("\"{to}\"");
        }
    }
    // Also handle unquoted compound segments if needed
    for (from, to) in mappings {
        if !from.is_empty() && result.contains(from) {
            result = result.replace(from, to);
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_string_literals_when_ignoring_whitespace() {
        let policy = DiffPolicy {
            ignore_whitespace: true,
            ignore_comments: false,
            ignore_object_modified_date: true,
        };
        let a = "SELECT  'hello   world'  FROM   ORDERS";
        let b = "SELECT 'hello   world' FROM ORDERS";
        let c = "SELECT 'hello world' FROM ORDERS";

        let na = normalize_sql(a, &policy, &BTreeMap::new());
        let nb = normalize_sql(b, &policy, &BTreeMap::new());
        let nc = normalize_sql(c, &policy, &BTreeMap::new());

        assert_eq!(na, nb);
        assert_ne!(na, nc);
    }

    #[test]
    fn strips_comments_only_when_configured() {
        let sql_a = "SELECT 1 -- trailing note\nFROM ORDERS";
        let sql_b = "SELECT 1\nFROM ORDERS";

        let keep_comments = DiffPolicy {
            ignore_whitespace: true,
            ignore_comments: false,
            ignore_object_modified_date: true,
        };
        assert_ne!(
            normalize_sql(sql_a, &keep_comments, &BTreeMap::new()),
            normalize_sql(sql_b, &keep_comments, &BTreeMap::new())
        );

        let drop_comments = DiffPolicy {
            ignore_whitespace: true,
            ignore_comments: true,
            ignore_object_modified_date: true,
        };
        assert_eq!(
            normalize_sql(sql_a, &drop_comments, &BTreeMap::new()),
            normalize_sql(sql_b, &drop_comments, &BTreeMap::new())
        );
    }

    #[test]
    fn applies_environment_mappings_outside_strings() {
        let policy = DiffPolicy::default();
        let mut mappings = BTreeMap::new();
        mappings.insert("APP_DB_DEV".to_string(), "APP_DB_PROD".to_string());

        let dev_sql = "SELECT 'APP_DB_DEV' AS label FROM [APP_DB_DEV].dbo.ORDERS";
        let prod_sql = "SELECT 'APP_DB_DEV' AS label FROM [APP_DB_PROD].dbo.ORDERS";

        assert_eq!(
            normalize_sql(dev_sql, &policy, &mappings),
            normalize_sql(prod_sql, &policy, &BTreeMap::new())
        );
    }
}
