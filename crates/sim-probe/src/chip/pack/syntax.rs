//! Bounded TOML subset. Preserve array-table order; never resolve includes.
use super::{Map, V};
use std::collections::BTreeMap;
pub type Doc = BTreeMap<String, Vec<Map>>;
type R<T> = Result<T, String>;
struct Parser<'a> {
    src: &'a str,
    i: usize,
}
impl Parser<'_> {
    fn peek(&self) -> u8 {
        self.src.as_bytes().get(self.i).copied().unwrap_or(0)
    }
    fn eat(&mut self, c: u8) -> bool {
        if self.peek() == c {
            self.i += 1;
            true
        } else {
            false
        }
    }
    fn need(&mut self, c: u8) -> R<()> {
        self.eat(c)
            .then_some(())
            .ok_or_else(|| format!("expected {}", c as char))
    }
    fn ws(&mut self) {
        while matches!(self.peek(), b' ' | b'\t' | b'\r') {
            self.i += 1
        }
    }
    fn comment(&mut self) {
        if self.eat(b'#') {
            while !matches!(self.peek(), 0 | b'\n') {
                self.i += 1
            }
        }
    }
    fn space(&mut self) {
        loop {
            self.ws();
            self.comment();
            if !self.eat(b'\n') {
                break;
            }
        }
    }
    fn key(&mut self) -> R<String> {
        let s = self.i;
        while self.peek().is_ascii_alphanumeric() || matches!(self.peek(), b'_' | b'-') {
            self.i += 1
        }
        if self.i == s {
            return Err("expected key".into());
        }
        Ok(self.src[s..self.i].into())
    }
    fn field(&mut self, m: &mut Map, d: u8) -> R<()> {
        let k = self.key()?;
        self.ws();
        self.need(b'=')?;
        self.ws();
        let v = self.value(d)?;
        if m.insert(k.clone(), v).is_some() {
            return Err(format!("duplicate key {k}"));
        }
        Ok(())
    }
    fn value(&mut self, d: u8) -> R<V> {
        if d > 8 {
            return Err("excessive nesting".into());
        }
        match self.peek() {
            b'"' => {
                let s = self.i;
                self.i += 1;
                while !self.eat(b'"') {
                    if matches!(self.peek(), 0 | b'\n') {
                        return Err("unterminated string".into());
                    }
                    if self.eat(b'\\') && self.peek() == 0 {
                        return Err("unterminated escape".into());
                    }
                    self.i += 1
                }
                crate::adapters::json::parse_json(&self.src[s..self.i]).map_err(|e| e.to_string())
            }
            b'[' => {
                self.i += 1;
                let mut a = vec![];
                self.space();
                while !self.eat(b']') {
                    a.push(self.value(d + 1)?);
                    self.space();
                    if self.eat(b']') {
                        break;
                    }
                    self.need(b',')?;
                    self.space()
                }
                Ok(V::Array(a))
            }
            b'{' => {
                self.i += 1;
                let mut m = Map::new();
                self.ws();
                if !self.eat(b'}') {
                    loop {
                        self.field(&mut m, d + 1)?;
                        self.ws();
                        if self.eat(b'}') {
                            break;
                        }
                        self.need(b',')?;
                        self.ws()
                    }
                }
                Ok(V::Object(m))
            }
            _ => {
                let token = self.key()?;
                match token.as_str() {
                    "true" => Ok(V::Bool(true)),
                    "false" => Ok(V::Bool(false)),
                    s => {
                        let (radix, s) = s.strip_prefix("0x").map_or((10, s), |x| (16, x));
                        if s.starts_with('_')
                            || s.ends_with('_')
                            || s.contains("__")
                            || (radix == 10 && s.len() > 1 && s.starts_with('0'))
                        {
                            return Err("invalid integer".into());
                        }
                        u64::from_str_radix(&s.replace('_', ""), radix)
                            .map(V::Uint)
                            .map_err(|_| format!("invalid integer {token}"))
                    }
                }
            }
        }
    }
    fn doc(&mut self) -> R<Doc> {
        let mut doc = Doc::from([(String::new(), vec![Map::new()])]);
        let mut section = String::new();
        loop {
            self.space();
            if self.i == self.src.len() {
                return Ok(doc);
            }
            if self.eat(b'[') {
                let array = self.eat(b'[');
                section = self.key()?;
                if self.eat(b'.') {
                    section.push('.');
                    section.push_str(&self.key()?)
                }
                self.need(b']')?;
                if array {
                    self.need(b']')?
                }
                match (section.as_str(), array) {
                    (
                        "board" | "esp32s3" | "chip" | "memory" | "factory" | "clock" | "remove"
                        | "reference_board",
                        false,
                    )
                    | (
                        "part"
                        | "net"
                        | "ip"
                        | "irq"
                        | "connection"
                        | "route"
                        | "reference_board.part"
                        | "reference_board.net",
                        true,
                    ) => (),
                    _ => return Err(format!("unknown table or wrong cardinality: {section}")),
                }
                let rows = doc.entry(section.clone()).or_default();
                if !array && !rows.is_empty() {
                    return Err(format!("duplicate table {section}"));
                }
                rows.push(Map::new())
            } else {
                self.field(doc.get_mut(&section).unwrap().last_mut().unwrap(), 0)?
            }
            self.ws();
            self.comment();
            if self.i < self.src.len() {
                self.need(b'\n')?
            }
        }
    }
}
pub fn parse(src: &str) -> R<Doc> {
    let mut p = Parser { src, i: 0 };
    p.doc().map_err(|msg| {
        let bytes = &src.as_bytes()[..p.i.min(src.len())];
        let line = 1 + bytes.iter().filter(|&&b| b == b'\n').count();
        let col = bytes.iter().rev().take_while(|&&b| b != b'\n').count() + 1;
        format!("{line}:{col}: {msg}")
    })
}
