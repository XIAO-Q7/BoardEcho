//! Board YAML grammar: indented maps and sequences, inline [] and {}, quoted
//! or plain scalars, and comments. No tags, aliases, or implicit coercions.
use crate::adapters::json::{parse_json, JsonValue as V};
use std::collections::BTreeMap;

fn split(s: &str, sep: char) -> Result<Vec<&str>, String> {
    let mut result = Vec::new();
    let mut stack = Vec::new();
    let mut quote = None;
    let mut escape = false;
    let mut start = 0;
    for (i, c) in s.char_indices() {
        if let Some(q) = quote {
            if escape {
                escape = false;
            } else if c == '\\' && q == '"' {
                escape = true;
            } else if c == q {
                quote = None;
            }
            continue;
        }
        match c {
            '\'' | '"' => quote = Some(c),
            '#' if sep == '#' && (i == 0 || s[..i].ends_with(char::is_whitespace)) => {
                return Ok(vec![&s[..i]])
            }
            '[' => stack.push(']'),
            '{' => stack.push('}'),
            ']' | '}' if stack.pop() != Some(c) => return Err("unmatched flow delimiter".into()),
            _ if c == sep && sep != '#' && stack.is_empty() => {
                result.push(s[start..i].trim());
                start = i + 1;
            }
            _ => {}
        }
    }
    if quote.is_some() || !stack.is_empty() {
        return Err("unterminated quote or flow collection".into());
    }
    result.push(s[start..].trim_end());
    Ok(result)
}
fn pair(s: &str) -> Result<(&str, &str), String> {
    let fields = split(s, ':')?;
    match fields.as_slice() {
        [k, v] if !k.trim().is_empty() => Ok((k.trim(), v.trim())),
        _ => Err(format!("expected key: value, got {s:?}")),
    }
}
fn put(map: &mut BTreeMap<String, V>, key: &str, value: V) -> Result<(), String> {
    if map.insert(key.into(), value).is_some() {
        return Err(format!("duplicate key {key}"));
    }
    Ok(())
}
fn flow(s: &str, depth: usize) -> Result<V, String> {
    if depth > 32 {
        return Err("YAML nesting limit exceeded".into());
    }
    let s = s.trim();
    if s.starts_with(['[', '{']) {
        let end = if s.starts_with('[') { ']' } else { '}' };
        let body = s[1..]
            .strip_suffix(end)
            .ok_or("unexpected text after flow collection")?;
        let fields = if body.trim().is_empty() {
            vec![]
        } else {
            split(body, ',')?
        };
        if s.starts_with('[') {
            return fields
                .into_iter()
                .map(|v| flow(v, depth + 1))
                .collect::<Result<_, _>>()
                .map(V::Array);
        }
        let mut map = BTreeMap::new();
        for f in fields {
            let (k, v) = pair(f)?;
            put(&mut map, k, flow(v, depth + 1)?)?;
        }
        Ok(V::Object(map))
    } else if s.starts_with('"') {
        parse_json(s)
    } else if let Some(v) = s.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')) {
        Ok(V::String(v.replace("''", "'")))
    } else if s.is_empty() || s.starts_with(['&', '*', '!', '|', '>']) {
        Err(format!("unsupported YAML scalar {s:?}"))
    } else {
        Ok(V::String(s.into()))
    }
}
struct Line<'a> {
    indent: usize,
    text: &'a str,
    number: usize,
}
struct Parser<'a> {
    lines: Vec<Line<'a>>,
    i: usize,
}
impl Parser<'_> {
    fn item(&mut self, indent: usize, text: &str, d: usize) -> Result<V, String> {
        if !text.is_empty() {
            return flow(text, d);
        }
        let child = self
            .lines
            .get(self.i)
            .filter(|l| l.indent > indent || (l.indent == indent && l.text.starts_with("- ")))
            .ok_or("expected an indented value")?
            .indent;
        self.block(child, d + 1)
    }
    fn block(&mut self, indent: usize, d: usize) -> Result<V, String> {
        if d > 32 {
            return Err("YAML nesting limit exceeded".into());
        }
        let seq = self.lines[self.i].text.starts_with("- ");
        let mut map = BTreeMap::new();
        let mut list = Vec::new();
        while let Some(l) = self.lines.get(self.i) {
            if l.indent < indent || (l.indent == indent && seq && !l.text.starts_with("- ")) {
                break;
            }
            if l.indent != indent {
                return Err(format!("unexpected indentation at line {}", l.number));
            }
            let t = l.text;
            self.i += 1;
            if seq {
                let t = t.strip_prefix("- ").ok_or("expected a sequence item")?;
                if !t.starts_with(['{', '[', '"', '\'']) && (t.contains(": ") || t.ends_with(':')) {
                    let (k, v) = pair(t)?;
                    let mut entry = BTreeMap::new();
                    put(&mut entry, k, self.item(indent + 2, v, d)?)?;
                    if self
                        .lines
                        .get(self.i)
                        .is_some_and(|l| l.indent == indent + 2)
                    {
                        let V::Object(rest) = self.block(indent + 2, d + 1)? else {
                            return Err("expected mapping continuation".into());
                        };
                        for (k, v) in rest {
                            put(&mut entry, &k, v)?;
                        }
                    }
                    list.push(V::Object(entry));
                } else {
                    list.push(self.item(indent, t, d)?);
                }
            } else {
                let (k, v) = pair(t)?;
                put(&mut map, k, self.item(indent, v, d)?)?;
            }
        }
        Ok(if seq { V::Array(list) } else { V::Object(map) })
    }
}
pub(super) fn parse(src: &str) -> Result<V, String> {
    let mut lines = Vec::new();
    for (i, raw) in src.lines().enumerate() {
        let text = split(raw, '#').map_err(|e| format!("line {}: {e}", i + 1))?[0].trim_end();
        if text.is_empty() || text == "---" {
            continue;
        }
        let stripped = text.trim_start_matches(' ');
        if stripped.starts_with('\t') {
            return Err(format!("tab indentation at line {}", i + 1));
        }
        lines.push(Line {
            indent: text.len() - stripped.len(),
            text: stripped,
            number: i + 1,
        });
    }
    if lines.is_empty() {
        return Err("empty YAML document".into());
    }
    let mut parser = Parser { lines, i: 0 };
    let doc = parser.block(0, 0).map_err(|e| {
        format!(
            "line {}: {e}",
            parser.lines[parser.i.saturating_sub(1)].number
        )
    })?;
    if parser.i != parser.lines.len() {
        return Err(format!(
            "unexpected content at line {}",
            parser.lines[parser.i].number
        ));
    }
    Ok(doc)
}
