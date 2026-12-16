//! Zero-dependency RFC 8259 JSON parser/serializer and FIPS 180-4 SHA-256 helper.
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq)]
pub enum JsonValue {
    Null,
    Bool(bool),
    Int(i64),
    Uint(u64),
    Float(f64),
    String(String),
    Array(Vec<JsonValue>),
    Object(BTreeMap<String, JsonValue>),
}

impl JsonValue {
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::String(s) => Some(s),
            _ => None,
        }
    }
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(b) => Some(*b),
            _ => None,
        }
    }
    pub fn as_u64(&self) -> Option<u64> {
        match self {
            Self::Uint(u) => Some(*u),
            Self::Int(i) if *i >= 0 => Some(*i as u64),
            _ => None,
        }
    }
    pub fn as_i64(&self) -> Option<i64> {
        match self {
            Self::Int(i) => Some(*i),
            Self::Uint(u) => i64::try_from(*u).ok(),
            _ => None,
        }
    }
    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Self::Float(f) => Some(*f),
            Self::Int(i) => Some(*i as f64),
            Self::Uint(u) => Some(*u as f64),
            _ => None,
        }
    }
    pub fn as_array(&self) -> Option<&[JsonValue]> {
        match self {
            Self::Array(a) => Some(a),
            _ => None,
        }
    }
    pub fn as_object(&self) -> Option<&BTreeMap<String, JsonValue>> {
        match self {
            Self::Object(o) => Some(o),
            _ => None,
        }
    }
    pub fn get(&self, key: &str) -> Option<&JsonValue> {
        self.as_object()?.get(key)
    }

    pub fn to_json_string(&self) -> String {
        let mut out = String::new();
        self.write_into(&mut out);
        out
    }

    fn write_into(&self, out: &mut String) {
        match self {
            Self::Null => out.push_str("null"),
            Self::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
            Self::Int(i) => out.push_str(&i.to_string()),
            Self::Uint(u) => out.push_str(&u.to_string()),
            Self::Float(f) => {
                if f.is_finite() {
                    let s = format!("{f}");
                    out.push_str(&s);
                    if !s.contains('.') && !s.contains('e') && !s.contains('E') {
                        out.push_str(".0");
                    }
                } else {
                    out.push_str("null");
                }
            }
            Self::String(s) => write_escaped_string(s, out),
            Self::Array(items) => {
                out.push('[');
                for (i, item) in items.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    item.write_into(out);
                }
                out.push(']');
            }
            Self::Object(map) => {
                out.push('{');
                for (i, (k, v)) in map.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    write_escaped_string(k, out);
                    out.push(':');
                    v.write_into(out);
                }
                out.push('}');
            }
        }
    }
}

pub fn obj(entries: impl IntoIterator<Item = (&'static str, JsonValue)>) -> JsonValue {
    let mut map = BTreeMap::new();
    for (k, v) in entries {
        map.insert(k.to_owned(), v);
    }
    JsonValue::Object(map)
}

fn write_escaped_string(s: &str, out: &mut String) {
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\x08' => out.push_str("\\b"),
            '\x0c' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                out.push_str(&format!("\\u{:04x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

pub fn parse_json(input: &str) -> Result<JsonValue, String> {
    parse_mode(input, false)
}
/// Bounded protocol grammar. Legacy adapters retain their duplicate-field policy.
pub fn parse_json_strict(input: &str) -> Result<JsonValue, String> {
    parse_mode(input, true)
}
fn parse_mode(input: &str, strict: bool) -> Result<JsonValue, String> {
    let mut p = Parser {
        strict,
        depth: 0,
        bytes: input.as_bytes(),
        pos: 0,
        provisioning: false,
    };
    let val = p.parse_value()?;
    p.skip_ws();
    if p.pos != p.bytes.len() {
        return Err(format!("trailing characters at byte {}", p.pos));
    }
    Ok(val)
}

struct Parser<'a> {
    strict: bool,
    depth: u8,
    bytes: &'a [u8],
    pos: usize,
    provisioning: bool,
}

impl<'a> Parser<'a> {
    fn skip_ws(&mut self) {
        while self.pos < self.bytes.len()
            && matches!(self.bytes[self.pos], b' ' | b'\t' | b'\r' | b'\n')
        {
            self.pos += 1;
        }
    }
    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }
    fn next_byte(&mut self) -> Result<u8, String> {
        let b = self
            .peek()
            .ok_or_else(|| format!("unexpected EOF at byte {}", self.pos))?;
        self.pos += 1;
        Ok(b)
    }
    fn parse_value(&mut self) -> Result<JsonValue, String> {
        self.skip_ws();
        match self
            .peek()
            .ok_or_else(|| format!("unexpected EOF at byte {}", self.pos))?
        {
            b'n' => {
                self.expect_literal(b"null")?;
                Ok(JsonValue::Null)
            }
            b't' => {
                self.expect_literal(b"true")?;
                Ok(JsonValue::Bool(true))
            }
            b'f' => {
                self.expect_literal(b"false")?;
                Ok(JsonValue::Bool(false))
            }
            b'"' => Ok(JsonValue::String(self.parse_string()?)),
            b'[' | b'{' => {
                if self.strict && self.depth >= 32 {
                    return Err("JSON nesting exceeds 32".into());
                }
                let object = self.peek() == Some(b'{');
                if self.strict {
                    self.depth += 1;
                }
                let result = if object {
                    self.parse_object()
                } else {
                    self.parse_array()
                };
                if self.strict {
                    self.depth -= 1;
                }
                result
            }
            b'-' | b'0'..=b'9' => self.parse_number(),
            other => Err(format!(
                "unexpected byte 0x{other:02x} at byte {}",
                self.pos
            )),
        }
    }
    fn expect_literal(&mut self, lit: &[u8]) -> Result<(), String> {
        if self.bytes[self.pos..].starts_with(lit) {
            self.pos += lit.len();
            Ok(())
        } else {
            Err(format!("expected literal at byte {}", self.pos))
        }
    }
    fn parse_string(&mut self) -> Result<String, String> {
        if self.next_byte()? != b'"' {
            return Err("expected '\"'".into());
        }
        let mut out = String::new();
        loop {
            let b = self.next_byte()?;
            match b {
                b'"' => return Ok(out),
                b'\\' => {
                    let esc = self.next_byte()?;
                    match esc {
                        b'"' => out.push('"'),
                        b'\\' => out.push('\\'),
                        b'/' => out.push('/'),
                        b'b' => out.push('\x08'),
                        b'f' => out.push('\x0c'),
                        b'n' => out.push('\n'),
                        b'r' => out.push('\r'),
                        b't' => out.push('\t'),
                        b'u' => {
                            let code = self.parse_hex4()?;
                            let scalar = if (0xd800..=0xdbff).contains(&code) {
                                self.expect_literal(b"\\u")?;
                                let low = self.parse_hex4()?;
                                if !(0xdc00..=0xdfff).contains(&low) {
                                    return Err("invalid surrogate pair".into());
                                }
                                0x10000 + (u32::from(code - 0xd800) << 10) + u32::from(low - 0xdc00)
                            } else {
                                u32::from(code)
                            };
                            let ch = char::from_u32(scalar)
                                .ok_or_else(|| format!("invalid unicode escape \\u{code:04x}"))?;
                            out.push(ch);
                        }
                        other => return Err(format!("invalid escape \\x{other:02x}")),
                    }
                }
                c if c < 0x20 => return Err("unescaped control character in string".into()),
                c => {
                    // Decode UTF-8 sequence starting at pos - 1
                    let start = self.pos - 1;
                    let width = if c < 0x80 {
                        1
                    } else if c & 0xe0 == 0xc0 {
                        2
                    } else if c & 0xf0 == 0xe0 {
                        3
                    } else if c & 0xf8 == 0xf0 {
                        4
                    } else {
                        return Err("invalid UTF-8 lead byte".into());
                    };
                    if start + width > self.bytes.len() {
                        return Err("truncated UTF-8 character".into());
                    }
                    let s = std::str::from_utf8(&self.bytes[start..start + width])
                        .map_err(|e| format!("invalid UTF-8: {e}"))?;
                    out.push_str(s);
                    self.pos = start + width;
                }
            }
        }
    }
    fn parse_hex4(&mut self) -> Result<u16, String> {
        if self.pos + 4 > self.bytes.len() {
            return Err("truncated \\uXXXX escape".into());
        }
        let s = std::str::from_utf8(&self.bytes[self.pos..self.pos + 4])
            .map_err(|_| "invalid hex escape".to_owned())?;
        self.pos += 4;
        if !s.bytes().all(|c| c.is_ascii_hexdigit()) {
            return Err("invalid hex escape".into());
        }
        u16::from_str_radix(s, 16).map_err(|_| format!("invalid hex escape {s}"))
    }
    fn parse_array(&mut self) -> Result<JsonValue, String> {
        self.pos += 1;
        let mut items = Vec::new();
        self.skip_ws();
        if self.peek() == Some(b']') {
            self.pos += 1;
            return Ok(JsonValue::Array(items));
        }
        loop {
            items.push(self.parse_value()?);
            self.skip_ws();
            match self.next_byte()? {
                b',' => continue,
                b']' => return Ok(JsonValue::Array(items)),
                _ => return Err(format!("expected ',' or ']' at byte {}", self.pos - 1)),
            }
        }
    }
    fn parse_object(&mut self) -> Result<JsonValue, String> {
        self.pos += 1;
        let mut map = BTreeMap::new();
        self.skip_ws();
        if self.peek() == Some(b'}') {
            self.pos += 1;
            return Ok(JsonValue::Object(map));
        }
        loop {
            self.skip_ws();
            if self.strict && map.len() >= 1024 {
                return Err("too many JSON object fields".into());
            }
            let key = self.parse_string()?;
            self.skip_ws();
            if self.next_byte()? != b':' {
                return Err(format!("expected ':' at byte {}", self.pos - 1));
            }
            let previous = self.provisioning;
            self.provisioning |= key == "efuse_keys";
            if self.strict && map.contains_key(&key) {
                return Err("duplicate JSON field".into());
            }
            if self.provisioning && map.contains_key(&key) {
                return Err("duplicate eFuse provisioning field".into());
            }
            let val = self.parse_value()?;
            self.provisioning = previous;
            map.insert(key, val);
            self.skip_ws();
            match self.next_byte()? {
                b',' => continue,
                b'}' => return Ok(JsonValue::Object(map)),
                _ => return Err(format!("expected ',' or '}}' at byte {}", self.pos - 1)),
            }
        }
    }
    fn parse_number(&mut self) -> Result<JsonValue, String> {
        let start = self.pos;
        if self.peek() == Some(b'-') {
            self.pos += 1;
        }
        let mut is_float = false;
        while let Some(b) = self.peek() {
            match b {
                b'0'..=b'9' => self.pos += 1,
                b'.' | b'e' | b'E' | b'+' | b'-' => {
                    is_float = true;
                    self.pos += 1;
                }
                _ => break,
            }
        }
        let s = std::str::from_utf8(&self.bytes[start..self.pos])
            .map_err(|_| "invalid number".to_owned())?;
        if self.strict {
            let digits = s.strip_prefix('-').unwrap_or(s);
            let mut pieces = digits.split(['e', 'E']);
            let mantissa = pieces.next().unwrap();
            let exp = pieces.next();
            let mut fraction = mantissa.split('.');
            let integer = fraction.next().unwrap();
            let valid = |v: &str| !v.is_empty() && v.bytes().all(|c| c.is_ascii_digit());
            if !valid(integer)
                || (integer.len() > 1 && integer.starts_with('0'))
                || fraction.next().is_some_and(|s| !valid(s))
                || fraction.next().is_some()
                || pieces.next().is_some()
                || exp.is_some_and(|s| !valid(s.trim_start_matches(['+', '-'])))
            {
                return Err("invalid JSON number".into());
            }
        }
        if is_float {
            let f: f64 = s.parse().map_err(|_| format!("invalid float {s}"))?;
            if self.strict && !f.is_finite() {
                return Err("number outside supported range".into());
            }
            Ok(JsonValue::Float(f))
        } else if s.starts_with('-') {
            let i: i64 = s.parse().map_err(|_| format!("invalid int {s}"))?;
            Ok(JsonValue::Int(i))
        } else {
            let u: u64 = s.parse().map_err(|_| format!("invalid uint {s}"))?;
            Ok(JsonValue::Uint(u))
        }
    }
}

pub(crate) const SHA256_IV: [u32; 8] = [
    0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
];

/// One compression step, without padding. The guest SHA peripheral supplies
/// its own blocks; the JSON adapter below supplies standard message padding.
pub(crate) fn sha256_compress(h: &mut [u32; 8], chunk: &[u8; 64]) {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];

    let mut w = [0u32; 64];
    for i in 0..16 {
        w[i] = u32::from_be_bytes([
            chunk[4 * i],
            chunk[4 * i + 1],
            chunk[4 * i + 2],
            chunk[4 * i + 3],
        ]);
    }
    for i in 16..64 {
        let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
        let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
        w[i] = w[i - 16]
            .wrapping_add(s0)
            .wrapping_add(w[i - 7])
            .wrapping_add(s1);
    }
    let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = *h;
    for i in 0..64 {
        let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
        let ch = (e & f) ^ ((!e) & g);
        let t1 = hh
            .wrapping_add(s1)
            .wrapping_add(ch)
            .wrapping_add(K[i])
            .wrapping_add(w[i]);
        let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
        let maj = (a & b) ^ (a & c) ^ (b & c);
        let t2 = s0.wrapping_add(maj);
        hh = g;
        g = f;
        f = e;
        e = d.wrapping_add(t1);
        d = c;
        c = b;
        b = a;
        a = t1.wrapping_add(t2);
    }
    for (slot, delta) in h.iter_mut().zip([a, b, c, d, e, f, g, hh]) {
        *slot = slot.wrapping_add(delta);
    }
}

/// Incremental FIPS 180-4 SHA-256. At most one partial block is retained.
#[derive(Clone)]
pub(crate) struct Sha256 {
    h: [u32; 8],
    tail: [u8; 64],
    len: u64,
}
impl Default for Sha256 {
    fn default() -> Self {
        Self {
            h: SHA256_IV,
            tail: [0; 64],
            len: 0,
        }
    }
}
impl Sha256 {
    pub(crate) fn update(&mut self, mut input: &[u8]) {
        let used = (self.len % 64) as usize;
        self.len = self.len.wrapping_add(input.len() as u64);
        if used != 0 {
            let take = input.len().min(64 - used);
            self.tail[used..used + take].copy_from_slice(&input[..take]);
            if used + take < 64 {
                return;
            }
            sha256_compress(&mut self.h, &self.tail);
            input = &input[take..];
        }
        let (blocks, rest) = input.as_chunks();
        for block in blocks {
            sha256_compress(&mut self.h, block)
        }
        self.tail[..rest.len()].copy_from_slice(rest);
    }
    pub(crate) fn finish(mut self) -> [u8; 32] {
        let used = (self.len % 64) as usize;
        let mut pad = [0; 128];
        pad[..used].copy_from_slice(&self.tail[..used]);
        pad[used] = 128;
        let end = if used < 56 { 64 } else { 128 };
        pad[end - 8..end].copy_from_slice(&self.len.wrapping_mul(8).to_be_bytes());
        for block in pad[..end].as_chunks().0 {
            sha256_compress(&mut self.h, block)
        }
        let mut out = [0; 32];
        for (bytes, word) in out.as_chunks_mut::<4>().0.iter_mut().zip(self.h) {
            bytes.copy_from_slice(&word.to_be_bytes())
        }
        out
    }
}
/// Standard FIPS 180-4 SHA-256 hex digest with zero external dependencies.
pub fn sha256_hex(data: &[u8]) -> String {
    let mut h = Sha256::default();
    h.update(data);
    h.finish().iter().map(|b| format!("{b:02x}")).collect()
}

pub fn encode_base64(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let bits = u32::from_be_bytes([
            0,
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ]);
        for i in 0..4 {
            out.push(if i > chunk.len() {
                '='
            } else {
                DIGITS[((bits >> (18 - i * 6)) & 63) as usize] as char
            });
        }
    }
    out
}

pub fn decode_base64(text: &str) -> Result<Vec<u8>, String> {
    let (groups, rest) = text.as_bytes().as_chunks::<4>();
    if !rest.is_empty() {
        return Err("invalid base64 length".into());
    }
    let mut out = Vec::with_capacity(groups.len() * 3);
    for (i, g) in groups.iter().enumerate() {
        let digit = |b: u8| match b {
            b'A'..=b'Z' => Ok(b - b'A'),
            b'a'..=b'z' => Ok(b - b'a' + 26),
            b'0'..=b'9' => Ok(b - b'0' + 52),
            b'+' => Ok(62),
            b'/' => Ok(63),
            _ => Err("invalid base64 digit"),
        };
        let (a, b) = (digit(g[0])?, digit(g[1])?);
        out.push(a << 2 | b >> 4);
        if g[2..] == *b"==" && i + 1 == groups.len() && b & 15 == 0 {
            break;
        }
        let c = digit(g[2])?;
        out.push(b << 4 | c >> 2);
        if g[3] == b'=' && i + 1 == groups.len() && c & 3 == 0 {
            break;
        }
        out.push(c << 6 | digit(g[3])?);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn json_roundtrip_and_sha256_known_vector() {
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        let raw = r#"{"a":1,"b":-2,"c":true,"d":"hi\n\"x\"","e":[null,1.5]}"#;
        let v = parse_json(raw).unwrap();
        assert_eq!(parse_json(&v.to_json_string()).unwrap(), v);
    }
}
