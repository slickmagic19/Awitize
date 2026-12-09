// Bounded, layout-tolerant navigation over InnerTube's deeply nested JSON.

use serde_json::Value;

pub enum Step<'a> {
    Key(&'a str),
    Idx(usize),
}

pub fn path<'a>(v: &'a Value, steps: &[Step<'_>]) -> Option<&'a Value> {
    let mut cur = v;
    for s in steps {
        cur = match s {
            Step::Key(k) => cur.as_object()?.get(*k)?,
            Step::Idx(i) => cur.as_array()?.get(*i)?,
        };
    }
    Some(cur)
}

pub fn field<'a>(v: Option<&'a Value>, key: &str) -> Option<&'a Value> {
    v?.as_object()?.get(key)
}

pub fn path_str(v: &Value, steps: &[Step<'_>]) -> Option<String> {
    text_of(path(v, steps)?)
}

// Plain text out of a string, a number, `{simpleText}` or `{runs:[{text}]}`.
pub fn text_of(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Object(o) => {
            if let Some(s) = o.get("simpleText").and_then(|x| x.as_str()) {
                return Some(s.to_string());
            }
            if let Some(runs) = o.get("runs").and_then(|x| x.as_array()) {
                let joined: String = runs
                    .iter()
                    .filter_map(|r| r.get("text").and_then(|t| t.as_str()))
                    .collect();
                if !joined.is_empty() {
                    return Some(joined);
                }
            }
            None
        }
        _ => None,
    }
}

// Breadth-first scan for every value stored under `key` — the safety net for
// when Google reshuffles renderer nesting.
pub fn find_all<'a>(root: &'a Value, key: &str, max_depth: usize, limit: usize) -> Vec<&'a Value> {
    let mut out: Vec<&Value> = Vec::new();
    let mut current: Vec<&Value> = vec![root];
    let mut depth = 0;
    while !current.is_empty() && depth <= max_depth && out.len() < limit {
        let mut next: Vec<&Value> = Vec::new();
        for el in current {
            match el {
                Value::Object(o) => {
                    if let Some(hit) = o.get(key) {
                        if out.len() < limit {
                            out.push(hit);
                        }
                    }
                    next.extend(o.values());
                }
                Value::Array(a) => next.extend(a.iter()),
                _ => {}
            }
        }
        current = next;
        depth += 1;
    }
    out
}

// First string value anywhere in the tree that starts with `prefix`.
pub fn find_str_prefix<'a>(root: &'a Value, prefix: &str, max_depth: usize) -> Option<&'a str> {
    let mut current: Vec<&Value> = vec![root];
    let mut depth = 0;
    while !current.is_empty() && depth <= max_depth {
        let mut next: Vec<&Value> = Vec::new();
        for el in current {
            match el {
                Value::Object(o) => {
                    for v in o.values() {
                        if let Value::String(s) = v {
                            if s.starts_with(prefix) {
                                return Some(s.as_str());
                            }
                        }
                        next.push(v);
                    }
                }
                Value::Array(a) => next.extend(a.iter()),
                Value::String(s)
                    if s.starts_with(prefix) => {
                        return Some(s.as_str());
                    }
                _ => {}
            }
        }
        current = next;
        depth += 1;
    }
    None
}

pub fn thumb_url(v: &Value) -> Option<String> {
    let candidates: Vec<Option<&Value>> = vec![
        path(
            v,
            &[s("musicThumbnailRenderer"), s("thumbnail"), s("thumbnails")],
        ),
        path(
            v,
            &[
                s("thumbnail"),
                s("musicThumbnailRenderer"),
                s("thumbnail"),
                s("thumbnails"),
            ],
        ),
        path(
            v,
            &[
                s("thumbnail"),
                s("croppedSquareThumbnailRenderer"),
                s("thumbnail"),
                s("thumbnails"),
            ],
        ),
        path(
            v,
            &[
                s("thumbnailRenderer"),
                s("musicThumbnailRenderer"),
                s("thumbnail"),
                s("thumbnails"),
            ],
        ),
        path(v, &[s("thumbnail"), s("thumbnails")]),
    ];
    for c in candidates.into_iter().flatten() {
        if let Some(url) = last_thumb(c) {
            return Some(url);
        }
    }
    for t in find_all(v, "thumbnail", 4, 8) {
        let inner = path(
            t,
            &[s("musicThumbnailRenderer"), s("thumbnail"), s("thumbnails")],
        )
        .or_else(|| t.as_object().and_then(|o| o.get("thumbnails")));
        if let Some(url) = inner.and_then(last_thumb) {
            return Some(url);
        }
    }
    None
}

fn last_thumb(list: &Value) -> Option<String> {
    let arr = list.as_array()?;
    arr.iter()
        .filter_map(|t| {
            t.as_object()
                .and_then(|o| o.get("url"))
                .and_then(|u| u.as_str())
        })
        .next_back()
        .map(|s| s.to_string())
}

fn s(k: &'static str) -> Step<'static> {
    Step::Key(k)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn path_and_text() {
        let v = json!({"a": {"runs": [{"text": "Hel"}, {"text": "lo"}]}});
        assert_eq!(path_str(&v, &[Step::Key("a")]), Some("Hello".to_string()));
        assert_eq!(path_str(&v, &[Step::Key("nope")]), None);
        assert_eq!(text_of(&json!({"simpleText": "x"})), Some("x".to_string()));
        assert_eq!(text_of(&json!(42)), Some("42".to_string()));
    }

    #[test]
    fn find_all_is_bounded() {
        let v = json!({"a": [{"b": {"c": 1}}, {"b": {"c": 2}}]});
        assert_eq!(find_all(&v, "b", 3, 10).len(), 2);
        assert_eq!(find_all(&v, "c", 9, 1).len(), 1);
    }

    #[test]
    fn thumb_prefers_last_url() {
        let v = json!({"thumbnail": {"musicThumbnailRenderer": {"thumbnail": {"thumbnails": [
            {"url": "small"}, {"url": "big"}
        ]}}}});
        assert_eq!(thumb_url(&v).as_deref(), Some("big"));
    }

    #[test]
    fn prefix_scan() {
        let v = json!({"deep": {"x": [{"y": "MPLYt123"}]}});
        assert_eq!(find_str_prefix(&v, "MPLYt", 9), Some("MPLYt123"));
    }
}
