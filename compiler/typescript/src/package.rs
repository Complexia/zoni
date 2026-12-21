//! `package.json` as Node 26 reads it to decide a file's module kind.
//!
//! Node does not parse the file as JSON. Its C++ reader
//! (`src/node_modules.cc`, `BindingData::GetPackageJSON`) runs simdjson's
//! On-Demand API: one pass that indexes the structural characters, and then
//! a walk over the top-level object that looks only at the fields Node
//! keeps (`name`, `main`, `type`, `exports`, `imports`, `scripts`). It
//! refuses the file ("Invalid package config") when:
//!
//! - it is not UTF-8, or a string holds an unescaped control character or
//!   is not closed (the indexing pass covers the whole file);
//! - after one optional byte order mark, it has no token, does not start
//!   with `{`, or its last token is not `}`;
//! - a top-level key is not a string, is not followed by `:`, or a value is
//!   not followed by `,` or `}`;
//! - a `name` or `type` value is not a string with valid escapes (any
//!   duplicate included), or an `exports` or `imports` string has an
//!   invalid escape, or an `exports`, `imports` or `scripts` object or
//!   array does not close.
//!
//! Keys are compared as written: `"typ\u0065"` is not `type`. Values are
//! unescaped: `"modul\u0065"` is `module`. A `type` other than `module` or
//! `commonjs` is ignored, so it does not undo an earlier one. Other values
//! are skipped by counting brackets, without checking what is inside them
//! (`{"a": [1,,2]}`, `{"a": tru}` and even `{"a": [}` are accepted), and
//! nothing after the top-level object's closing `}` is read
//! (`{"type":"module"}}` and `{"type":"module"} {}` are accepted, `{..} x`
//! is not, since its last token is `x`).
//!
//! The `exports` and `imports` that Node keeps (the last object, array or
//! string of each) are parsed again with `JSON.parse`, if they start with
//! `{` or `[`, when Node's ES module loader looks up a `.ts` or `.js`
//! file's format (to import it, or to load it as an ES module): see
//! [`PackageConfig::json_error`].

/// What Node keeps of a `package.json`.
#[derive(Debug, Default)]
pub(crate) struct PackageConfig {
    /// The last `type` that is `module` or `commonjs`.
    pub kind: Option<&'static str>,
    /// The `exports` and `imports` values Node keeps: the raw text of an
    /// object or an array, or the unescaped contents of a string.
    pub exports: Option<String>,
    pub imports: Option<String>,
}

impl PackageConfig {
    /// Why Node fails to import a `.ts` file in this package (or to load
    /// one as an ES module): its `exports` or `imports` starts with `{` or
    /// `[` and is not valid JSON. Node then throws `JSON.parse`'s
    /// `SyntaxError`. `.cts` and `.mts` files are not affected, nor is a
    /// CommonJS `.ts` file run directly (`node f.ts`).
    pub fn json_error(&self) -> Option<String> {
        [("exports", &self.exports), ("imports", &self.imports)].into_iter().find_map(|(field, v)| {
            let v = v.as_deref()?;
            (v.starts_with(['{', '[']) && !valid_json(v)).then(|| format!("its `\"{field}\"` field is not valid JSON"))
        })
    }
}

#[derive(Clone, Copy)]
struct Token {
    start: usize,
    /// One past the last byte (for a string, past its closing quote).
    end: usize,
    byte: u8,
}

fn is_ws(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | b'\r')
}

fn is_structural(b: u8) -> bool {
    matches!(b, b'{' | b'}' | b'[' | b']' | b':' | b',')
}

/// The tokens of `text` as simdjson indexes them: each structural
/// character, each string, and each other run of characters.
fn tokens(text: &[u8]) -> Result<Vec<Token>, String> {
    let mut out = vec![];
    let mut i = 0;
    while i < text.len() {
        let b = text[i];
        if is_ws(b) {
            i += 1;
        } else if is_structural(b) {
            out.push(Token { start: i, end: i + 1, byte: b });
            i += 1;
        } else if b == b'"' {
            let start = i;
            i += 1;
            loop {
                match text.get(i) {
                    None => return Err("a string is not closed".into()),
                    Some(b'"') => break,
                    Some(b'\\') => i += 2,
                    Some(c) if *c < 0x20 => return Err("a string holds an unescaped control character".into()),
                    Some(_) => i += 1,
                }
            }
            i += 1;
            out.push(Token { start, end: i, byte: b'"' });
        } else {
            let start = i;
            while i < text.len() && !is_ws(text[i]) && !is_structural(text[i]) && text[i] != b'"' {
                i += 1;
            }
            out.push(Token { start, end: i, byte: b });
        }
    }
    Ok(out)
}

/// The contents of the string token `t`, unescaped as simdjson does, or
/// `None` for an invalid escape.
fn unescape(raw: &str) -> Option<String> {
    let mut out = String::new();
    let mut chars = raw.chars();
    let hex = |chars: &mut std::str::Chars| -> Option<u32> {
        let s: String = chars.by_ref().take(4).collect();
        if s.len() == 4 && s.bytes().all(|b| b.is_ascii_hexdigit()) { u32::from_str_radix(&s, 16).ok() } else { None }
    };
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        out.push(match chars.next()? {
            '"' => '"',
            '\\' => '\\',
            '/' => '/',
            'b' => '\u{8}',
            'f' => '\u{c}',
            'n' => '\n',
            'r' => '\r',
            't' => '\t',
            'u' => {
                let hi = hex(&mut chars)?;
                if (0xD800..0xDC00).contains(&hi) {
                    if chars.next()? != '\\' || chars.next()? != 'u' {
                        return None;
                    }
                    let lo = hex(&mut chars)?;
                    if !(0xDC00..0xE000).contains(&lo) {
                        return None;
                    }
                    char::from_u32(0x10000 + ((hi - 0xD800) << 10) + (lo - 0xDC00))?
                } else {
                    char::from_u32(hi)?
                }
            }
            _ => return None,
        });
    }
    Some(out)
}

/// Read `bytes` as Node reads a `package.json`, or say why Node refuses it.
pub(crate) fn read(bytes: &[u8]) -> Result<PackageConfig, String> {
    let text = std::str::from_utf8(bytes).map_err(|e| format!("not UTF-8: {e}"))?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let toks = tokens(text.as_bytes())?;
    let (Some(first), Some(last)) = (toks.first(), toks.last()) else { return Err("it is empty".into()) };
    if first.byte != b'{' {
        return Err("it is not a JSON object".into());
    }
    if last.byte != b'}' {
        return Err("it does not end with the `}` of its object".into());
    }
    let tok = |i: usize| toks.get(i).copied();
    let string = |t: Option<Token>| -> Option<String> {
        let t = t.filter(|t| t.byte == b'"')?;
        unescape(&text[t.start + 1..t.end - 1])
    };
    let mut cfg = PackageConfig::default();
    let mut p = 1;
    if tok(p).is_some_and(|t| t.byte == b'}') {
        return Ok(cfg);
    }
    loop {
        let key = tok(p).filter(|t| t.byte == b'"').ok_or("a key is not a string")?;
        if tok(p + 1).is_none_or(|t| t.byte != b':') {
            return Err("a key is not followed by `:`".into());
        }
        let v = p + 2;
        let value = tok(v).ok_or("a value is missing")?;
        let field = &text[key.start + 1..key.end - 1];
        // The index after the value, if Node consumed it.
        let mut consumed = None;
        match field {
            "name" | "type" => {
                let s = string(Some(value)).ok_or_else(|| format!("its \"{field}\" is not a string"))?;
                if field == "type" {
                    match s.as_str() {
                        "module" => cfg.kind = Some("module"),
                        "commonjs" => cfg.kind = Some("commonjs"),
                        _ => {}
                    }
                }
                consumed = Some(v + 1);
            }
            "exports" | "imports" | "scripts" => match value.byte {
                b'{' | b'[' if field != "scripts" || value.byte == b'{' => {
                    let end = skip(&toks, v).ok_or_else(|| format!("its \"{field}\" does not close"))?;
                    if field != "scripts" {
                        let raw = text[value.start..toks[end - 1].end].to_string();
                        if field == "exports" { cfg.exports = Some(raw) } else { cfg.imports = Some(raw) }
                    }
                    consumed = Some(end);
                }
                b'"' if field != "scripts" => {
                    let s = string(Some(value)).ok_or_else(|| format!("its \"{field}\" has an invalid escape"))?;
                    if field == "exports" { cfg.exports = Some(s) } else { cfg.imports = Some(s) }
                    consumed = Some(v + 1);
                }
                _ => {}
            },
            _ => {}
        }
        p = match consumed {
            Some(p) => p,
            None => skip(&toks, v).ok_or("a value does not close")?,
        };
        match tok(p).map(|t| t.byte) {
            Some(b'}') => return Ok(cfg),
            Some(b',') => p += 1,
            _ => return Err("a value is not followed by `,` or `}`".into()),
        }
    }
}

/// Skip the value that starts at token `v` as simdjson's `skip_child`
/// does, by counting brackets of either kind, and return the index of the
/// token after it, or `None` if the brackets never close.
fn skip(toks: &[Token], v: usize) -> Option<usize> {
    let mut depth = 1;
    let mut i = v;
    // The first token: an opening bracket (or a `:` or `,`) leaves the
    // value open, a closing bracket or any other token is the whole value.
    match toks[i].byte {
        b'[' | b'{' | b':' | b',' => i += 1,
        b'"' if toks.get(i + 1).is_some_and(|t| t.byte == b':') => i += 2,
        _ => return Some(i + 1),
    }
    while let Some(t) = toks.get(i) {
        i += 1;
        match t.byte {
            b'[' | b'{' => depth += 1,
            b']' | b'}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => {}
        }
    }
    None
}

/// Whether `text` is one JSON value as `JSON.parse` reads it.
fn valid_json(text: &str) -> bool {
    let b = text.as_bytes();
    let mut i = 0;
    let ws = |i: &mut usize| {
        while *i < b.len() && is_ws(b[*i]) {
            *i += 1;
        }
    };
    // Open containers: `true` for an object.
    let mut stack: Vec<bool> = vec![];
    loop {
        ws(&mut i);
        // A value.
        match b.get(i) {
            Some(b'{') | Some(b'[') => {
                let object = b[i] == b'{';
                i += 1;
                ws(&mut i);
                if b.get(i) == Some(if object { &b'}' } else { &b']' }) {
                    i += 1;
                } else {
                    stack.push(object);
                    if object && !key(b, &mut i, &ws) {
                        return false;
                    }
                    continue;
                }
            }
            Some(b'"') => {
                if !json_string(b, &mut i) {
                    return false;
                }
            }
            Some(b't') if b[i..].starts_with(b"true") => i += 4,
            Some(b'f') if b[i..].starts_with(b"false") => i += 5,
            Some(b'n') if b[i..].starts_with(b"null") => i += 4,
            Some(b'-' | b'0'..=b'9') => {
                if !json_number(b, &mut i) {
                    return false;
                }
            }
            _ => return false,
        }
        // After a value: close containers, or go on to the next element.
        loop {
            ws(&mut i);
            let Some(&object) = stack.last() else {
                return i == b.len();
            };
            match b.get(i) {
                Some(b',') => {
                    i += 1;
                    if object && !key(b, &mut i, &ws) {
                        return false;
                    }
                    break;
                }
                Some(b'}') if object => {
                    i += 1;
                    stack.pop();
                }
                Some(b']') if !object => {
                    i += 1;
                    stack.pop();
                }
                _ => return false,
            }
        }
    }
}

/// A key and its `:`.
fn key(b: &[u8], i: &mut usize, ws: &dyn Fn(&mut usize)) -> bool {
    ws(i);
    if b.get(*i) != Some(&b'"') || !json_string(b, i) {
        return false;
    }
    ws(i);
    if b.get(*i) != Some(&b':') {
        return false;
    }
    *i += 1;
    true
}

fn json_string(b: &[u8], i: &mut usize) -> bool {
    *i += 1;
    while let Some(&c) = b.get(*i) {
        *i += 1;
        match c {
            b'"' => return true,
            b'\\' => match b.get(*i) {
                Some(b'"' | b'\\' | b'/' | b'b' | b'f' | b'n' | b'r' | b't') => *i += 1,
                Some(b'u') if b.len() >= *i + 5 && b[*i + 1..*i + 5].iter().all(u8::is_ascii_hexdigit) => *i += 5,
                _ => return false,
            },
            c if c < 0x20 => return false,
            _ => {}
        }
    }
    false
}

fn json_number(b: &[u8], i: &mut usize) -> bool {
    let digits = |i: &mut usize| {
        let s = *i;
        while b.get(*i).is_some_and(u8::is_ascii_digit) {
            *i += 1;
        }
        *i > s
    };
    if b.get(*i) == Some(&b'-') {
        *i += 1;
    }
    match b.get(*i) {
        Some(b'0') => *i += 1,
        Some(b'1'..=b'9') => {
            digits(i);
        }
        _ => return false,
    }
    if b.get(*i) == Some(&b'.') {
        *i += 1;
        if !digits(i) {
            return false;
        }
    }
    if matches!(b.get(*i), Some(b'e' | b'E')) {
        *i += 1;
        if matches!(b.get(*i), Some(b'+' | b'-')) {
            *i += 1;
        }
        if !digits(i) {
            return false;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kind(json: &str) -> Result<Option<&'static str>, String> {
        read(json.as_bytes()).map(|c| c.kind)
    }

    /// Each case was checked in Node 26.8.
    #[test]
    fn reads_like_node() {
        assert_eq!(kind(r#"{"type":"module"}"#), Ok(Some("module")));
        assert_eq!(kind(r#"{"typ\u0065":"module"}"#), Ok(None));
        assert_eq!(kind(r#"{"type":"modul\u0065"}"#), Ok(Some("module")));
        assert_eq!(kind(r#"{"type":"module"}}"#), Ok(Some("module")));
        assert_eq!(kind(r#"{"type":"module"}{}"#), Ok(Some("module")));
        assert_eq!(kind(r#"{"type":"module"} {"type":"commonjs"}"#), Ok(Some("module")));
        assert_eq!(kind(r#"{"type":"module","type":"Module"}"#), Ok(Some("module")));
        assert_eq!(kind(r#"{"a": [1,,2], "b": tru, "c": {1:2}, "d": [}, "e": ], "type":"module"}"#), Ok(Some("module")));
        assert_eq!(kind(r#"{"main": 5, "main": "a\x", "exports": x, "scripts": [x], "type":"module"}"#), Ok(Some("module")));
        assert_eq!(kind(r#"{"a": "\x", "b": "\u12", "type":"module"}"#), Ok(Some("module")));
        assert_eq!(kind("{\"c\": a\u{1}b, \"type\":\"module\"}"), Ok(Some("module")));
        assert_eq!(kind(r#"{"type":"\ud800\udc00"}"#), Ok(None));
        for bad in [
            r#"{"type":"module"} x"#,
            r#"{"type":"module"}]"#,
            r#"{"type":"module" "a":1}"#,
            r#"{"a": [1, "type":"module"}"#,
            r#"{1: 2, "type":"module"}"#,
            r#"{"type":"mod\x"}"#,
            r#"{"type":"\ud800"}"#,
            r#"{"type":"\udc00"}"#,
            r#"{"name": "a\x"}"#,
            r#"{"exports": "a\x"}"#,
            r#"{"exports": [, "type":"module"}"#,
            r#"{"scripts": {"a": [}, "type":"module"}"#,
            "{\"a\": \"\t\", \"type\":\"module\"}",
            r#"{"type":"module", "a": "unclosed}"#,
            "{\"type\":\"module\"\u{c}}",
            r#"{"exports": }"#,
            r#"{"a": }"#,
            "",
            " ",
        ] {
            assert!(kind(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn json_parse_of_exports() {
        let err = |json: &str| read(json.as_bytes()).unwrap().json_error();
        assert!(err(r#"{"exports": [1,,]}"#).is_some());
        assert!(err(r#"{"imports": {"a": 1,}}"#).is_some());
        assert!(err(r#"{"exports": "[1,,]"}"#).is_some());
        assert!(err(r#"{"exports": "\u005b1,,]"}"#).is_some());
        assert!(err(r#"{"exports": [01]}"#).is_some());
        assert!(err(r#"{"exports": ["\x"]}"#).is_some());
        assert!(err(r#"{"exports": [1,,], "exports": 5}"#).is_some());
        assert!(err(r#"{"exports": "abc"}"#).is_none());
        assert!(err(r#"{"exports": " [1,,]"}"#).is_none());
        assert!(err(r#"{"exports": [1,,], "exports": "x"}"#).is_none());
        assert!(err(r#"{"exports": {"a": "\ud800", "b": [1e400, -0.5, true, null]}}"#).is_none());
    }
}
