//! Completion items: parsing, snippet stripping and filtering as you type.

use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub label: String,
    pub detail: Option<String>,
    pub kind: Option<u64>,
    pub sort: String,
    pub filter: String,
    /// Replacement for the word before the cursor.
    pub insert: String,
    /// Start (line, character) of the server's `textEdit` range.
    pub edit_start: Option<(u32, u32)>,
}

/// Remove snippet syntax: `$1`, `${1}`, `${1:text}` (keeps `text`),
/// `${1|a,b|}` (keeps `a`), `$0`, and unescape `\$ \} \\`.
pub fn strip_snippet(s: &str) -> String {
    fn go(chars: &[char], i: &mut usize, out: &mut String, in_braces: bool) {
        while *i < chars.len() {
            let c = chars[*i];
            match c {
                '\\' if *i + 1 < chars.len() && matches!(chars[*i + 1], '$' | '}' | '\\') => {
                    out.push(chars[*i + 1]);
                    *i += 2;
                }
                '}' if in_braces => return,
                '$' => {
                    *i += 1;
                    match chars.get(*i) {
                        Some(d) if d.is_ascii_digit() => {
                            while chars.get(*i).is_some_and(|c| c.is_ascii_digit()) {
                                *i += 1;
                            }
                        }
                        Some('{') => {
                            *i += 1;
                            while chars.get(*i).is_some_and(|c| c.is_ascii_digit()) {
                                *i += 1;
                            }
                            match chars.get(*i) {
                                Some(':') => {
                                    *i += 1;
                                    go(chars, i, out, true);
                                    *i += 1; // closing brace
                                }
                                Some('|') => {
                                    *i += 1;
                                    let mut first = true;
                                    while *i < chars.len() && chars[*i] != '|' {
                                        if chars[*i] == ',' {
                                            first = false;
                                        } else if first {
                                            out.push(chars[*i]);
                                        }
                                        *i += 1;
                                    }
                                    *i += 1;
                                    if chars.get(*i) == Some(&'}') {
                                        *i += 1;
                                    }
                                }
                                _ => {
                                    if chars.get(*i) == Some(&'}') {
                                        *i += 1;
                                    }
                                }
                            }
                        }
                        // `$name` variables and a lone `$`: keep verbatim.
                        _ => out.push('$'),
                    }
                }
                c => {
                    out.push(c);
                    *i += 1;
                }
            }
        }
    }
    let chars: Vec<char> = s.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    go(&chars, &mut i, &mut out, false);
    out
}

fn pos_of(v: &Value) -> Option<(u32, u32)> {
    Some((v.get("line")?.as_u64()? as u32, v.get("character")?.as_u64()? as u32))
}

fn parse_item(v: &Value) -> Option<Item> {
    let label = v.get("label")?.as_str()?.to_string();
    let snippet = v.get("insertTextFormat").and_then(Value::as_u64) == Some(2);
    let fix = |s: &str| if snippet { strip_snippet(s) } else { s.to_string() };
    let (insert, edit_start) = match v.get("textEdit") {
        Some(te) if te.get("newText").is_some() => {
            let range = te.get("range").or_else(|| te.get("replace")).or_else(|| te.get("insert"));
            (fix(te.get("newText")?.as_str()?), range.and_then(|r| pos_of(r.get("start")?)))
        }
        _ => (fix(v.get("insertText").and_then(Value::as_str).unwrap_or(&label)), None),
    };
    Some(Item {
        filter: v.get("filterText").and_then(Value::as_str).unwrap_or(&label).to_string(),
        detail: v.get("detail").and_then(Value::as_str).map(str::to_string),
        kind: v.get("kind").and_then(Value::as_u64),
        sort: v.get("sortText").and_then(Value::as_str).unwrap_or(&label).to_string(),
        label,
        insert,
        edit_start,
    })
}

/// Items of a `textDocument/completion` result (`CompletionItem[]` or
/// `CompletionList`).
pub fn parse_response(v: &Value) -> Vec<Item> {
    let list = v.get("items").unwrap_or(v);
    list.as_array().map(|a| a.iter().filter_map(parse_item).collect()).unwrap_or_default()
}

/// Rank of `prefix` in `candidate` (higher is better); `None` when no match.
fn rank_one(prefix: &str, candidate: &str) -> Option<i32> {
    if prefix.is_empty() {
        return Some(0);
    }
    if candidate.starts_with(prefix) {
        return Some(400);
    }
    let (p, c) = (prefix.to_lowercase(), candidate.to_lowercase());
    if c.starts_with(&p) {
        return Some(300);
    }
    if c.contains(&p) {
        return Some(200);
    }
    let mut it = c.chars();
    p.chars().all(|pc| it.any(|cc| cc == pc)).then_some(100)
}

/// Indices of `items` matching `prefix`, best first (ties by server order,
/// then `sortText`). At most `cap`.
pub fn filter(items: &[Item], prefix: &str, cap: usize) -> Vec<usize> {
    let mut hits: Vec<(i32, usize)> =
        items.iter().enumerate().filter_map(|(i, it)| rank_one(prefix, &it.filter).map(|r| (r, i))).collect();
    hits.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| items[a.1].sort.cmp(&items[b.1].sort)).then(a.1.cmp(&b.1)));
    hits.into_iter().take(cap).map(|(_, i)| i).collect()
}

/// Whether `c` continues a completion word.
pub fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Byte index in `line_prefix` where the word being typed starts.
pub fn word_start(line_prefix: &str) -> usize {
    let mut start = line_prefix.len();
    for (i, c) in line_prefix.char_indices().rev() {
        if !is_word_char(c) {
            break;
        }
        start = i;
    }
    start
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn snippets_are_stripped() {
        assert_eq!(strip_snippet("foo($1)$0"), "foo()");
        assert_eq!(strip_snippet("foo(${1:arg}, ${2:other})"), "foo(arg, other)");
        assert_eq!(strip_snippet("${1|a,b,c|} x"), "a x");
        assert_eq!(strip_snippet("a\\$b \\} \\\\"), "a$b } \\");
        assert_eq!(strip_snippet("${1:${2:nested}}!"), "nested!");
        assert_eq!(strip_snippet("${0}"), "");
        assert_eq!(strip_snippet("plain"), "plain");
        assert_eq!(strip_snippet("日本$1é"), "日本é");
    }

    #[test]
    fn parses_list_and_array() {
        let item = json!({"label": "push", "kind": 2, "detail": "fn(&mut self, T)",
            "insertTextFormat": 2, "textEdit": {"newText": "push(${1:value})$0",
            "range": {"start": {"line": 3, "character": 4}, "end": {"line": 3, "character": 6}}}});
        let plain = json!({"label": "len", "insertText": "len"});
        for v in [json!({"isIncomplete": false, "items": [item, plain]}), json!([item, plain])] {
            let items = parse_response(&v);
            assert_eq!(items.len(), 2);
            assert_eq!(items[0].insert, "push(value)");
            assert_eq!(items[0].edit_start, Some((3, 4)));
            assert_eq!(items[0].kind, Some(2));
            assert_eq!(items[1].insert, "len");
            assert_eq!(items[1].edit_start, None);
        }
        assert!(parse_response(&json!(null)).is_empty());
    }

    #[test]
    fn insert_text_falls_back_to_label() {
        let items = parse_response(&json!([{"label": "x"}]));
        assert_eq!(items[0].insert, "x");
        // A non-snippet insert keeps `$`.
        let items = parse_response(&json!([{"label": "$x", "insertText": "$x"}]));
        assert_eq!(items[0].insert, "$x");
    }

    fn items(labels: &[&str]) -> Vec<Item> {
        parse_response(&Value::Array(labels.iter().map(|l| json!({"label": l})).collect()))
    }

    #[test]
    fn filtering_ranks_prefix_first() {
        let it = items(&["to_string", "string_len", "String", "Strong", "xyz"]);
        let hits: Vec<&str> = filter(&it, "str", 10).iter().map(|&i| it[i].label.as_str()).collect();
        assert_eq!(hits, vec!["string_len", "String", "Strong", "to_string"]);
        let all = filter(&it, "", 3);
        assert_eq!(all.len(), 3);
        assert!(filter(&it, "zzz", 10).is_empty());
        // Case-sensitive prefix wins; subsequence matches come last.
        let hits: Vec<&str> = filter(&it, "St", 10).iter().map(|&i| it[i].label.as_str()).collect();
        assert_eq!(hits, vec!["String", "Strong", "string_len", "to_string"]);
        let hits: Vec<&str> = filter(&it, "sg", 10).iter().map(|&i| it[i].label.as_str()).collect();
        assert!(hits.contains(&"String") && !hits.contains(&"xyz"));
    }

    #[test]
    fn word_starts() {
        assert_eq!(word_start("let foo = bar.ba"), 14);
        assert_eq!(word_start("x."), 2);
        assert_eq!(word_start("héllo"), 0);
        assert_eq!(word_start(""), 0);
    }
}
