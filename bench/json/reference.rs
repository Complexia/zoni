// The same validator in idiomatic Rust, written by hand: a byte slice, a
// token loop, `match` on bytes and a `Vec` as the container stack. It accepts
// exactly what examples/json/json.ts accepts (RFC 8259, strict UTF-8, at most
// 256 levels of nesting).
//
//   reference FILE N   validates FILE N times, every other time without its
//                      last byte, and prints how many calls said "valid"
//   reference --check  reads `validateJson<TAB>hex:..` lines (the corpus
//                      format) on stdin and prints `true` or `false` for each
use std::{env, fs};

const MAX_DEPTH: usize = 256;

#[derive(Clone, Copy, PartialEq)]
enum Expect {
    Value,
    FirstValue,
    FirstKey,
    Key,
    Colon,
    After,
}

/// Length of the well-formed UTF-8 sequence at the start of `s` (whose first
/// byte is >= 0x80), or `None` (RFC 3629, section 4).
fn utf8_len(s: &[u8]) -> Option<usize> {
    let cont = |i: usize| s.get(i).is_some_and(|b| (0x80..=0xbf).contains(b));
    let (len, lo, hi) = match s[0] {
        0xc2..=0xdf => (2, 0x80, 0xbf),
        0xe0 => (3, 0xa0, 0xbf),
        0xe1..=0xec | 0xee..=0xef => (3, 0x80, 0xbf),
        0xed => (3, 0x80, 0x9f),
        0xf0 => (4, 0x90, 0xbf),
        0xf1..=0xf3 => (4, 0x80, 0xbf),
        0xf4 => (4, 0x80, 0x8f),
        _ => return None,
    };
    let second = *s.get(1)?;
    if second < lo || second > hi || !(2..len).all(cont) {
        return None;
    }
    Some(len)
}

/// Index just after the string whose opening quote is at `s[i - 1]`.
fn string_end(s: &[u8], mut i: usize) -> Option<usize> {
    loop {
        match *s.get(i)? {
            b'"' => return Some(i + 1),
            b'\\' => match *s.get(i + 1)? {
                b'"' | b'\\' | b'/' | b'b' | b'f' | b'n' | b'r' | b't' => i += 2,
                b'u' if s.get(i + 2..i + 6)?.iter().all(u8::is_ascii_hexdigit) => i += 6,
                _ => return None,
            },
            0..=0x1f => return None,
            0x20..=0x7f => i += 1,
            _ => i += utf8_len(&s[i..])?,
        }
    }
}

fn digits(s: &[u8], mut i: usize) -> usize {
    while s.get(i).is_some_and(u8::is_ascii_digit) {
        i += 1;
    }
    i
}

/// Index just after the number starting at `i`.
fn number_end(s: &[u8], mut i: usize) -> Option<usize> {
    if s[i] == b'-' {
        i += 1;
    }
    i = match *s.get(i)? {
        b'0' => i + 1,
        b'1'..=b'9' => digits(s, i + 1),
        _ => return None,
    };
    if s.get(i) == Some(&b'.') {
        let j = digits(s, i + 1);
        if j == i + 1 {
            return None;
        }
        i = j;
    }
    if matches!(s.get(i), Some(b'e' | b'E')) {
        i += 1;
        if matches!(s.get(i), Some(b'+' | b'-')) {
            i += 1;
        }
        let j = digits(s, i);
        if j == i {
            return None;
        }
        i = j;
    }
    Some(i)
}

pub fn validate(s: &[u8]) -> bool {
    let mut stack: Vec<bool> = Vec::with_capacity(32); // true = object
    let mut expect = Expect::Value;
    let mut i = 0;
    loop {
        while matches!(s.get(i), Some(b' ' | b'\t' | b'\n' | b'\r')) {
            i += 1;
        }
        let Some(&c) = s.get(i) else {
            return expect == Expect::After && stack.is_empty();
        };
        match (c, expect) {
            (b']' | b'}', _) => {
                let Some(&object) = stack.last() else { return false };
                let first = if object { Expect::FirstKey } else { Expect::FirstValue };
                if (c == b'}') != object || (expect != Expect::After && expect != first) {
                    return false;
                }
                stack.pop();
                i += 1;
                expect = Expect::After;
            }
            (b',', Expect::After) if !stack.is_empty() => {
                expect = if stack[stack.len() - 1] { Expect::Key } else { Expect::Value };
                i += 1;
            }
            (_, Expect::After) => return false,
            (b':', Expect::Colon) => {
                expect = Expect::Value;
                i += 1;
            }
            (_, Expect::Colon) => return false,
            (b'"', _) => {
                let Some(end) = string_end(s, i + 1) else { return false };
                i = end;
                expect = if matches!(expect, Expect::Key | Expect::FirstKey) { Expect::Colon } else { Expect::After };
            }
            (_, Expect::Key | Expect::FirstKey) => return false,
            (b'{' | b'[', _) => {
                if stack.len() >= MAX_DEPTH {
                    return false;
                }
                stack.push(c == b'{');
                i += 1;
                expect = if c == b'{' { Expect::FirstKey } else { Expect::FirstValue };
            }
            _ => {
                let end = match c {
                    b't' if s[i..].starts_with(b"true") => i + 4,
                    b'f' if s[i..].starts_with(b"false") => i + 5,
                    b'n' if s[i..].starts_with(b"null") => i + 4,
                    b'-' | b'0'..=b'9' => match number_end(s, i) {
                        Some(e) => e,
                        None => return false,
                    },
                    _ => return false,
                };
                i = end;
                expect = Expect::After;
            }
        }
    }
}

fn main() {
    let a: Vec<String> = env::args().collect();
    if a[1] == "--check" {
        for line in std::io::stdin().lines() {
            let line = line.unwrap();
            let h = line.split('\t').nth(1).unwrap().trim_start_matches("hex:");
            let b: Vec<u8> = (0..h.len()).step_by(2).map(|i| u8::from_str_radix(&h[i..i + 2], 16).unwrap()).collect();
            println!("{}", validate(&b));
        }
        return;
    }
    let data = fs::read(&a[1]).unwrap();
    let n: usize = a[2].parse().unwrap();
    let mut valid = 0;
    for k in 0..n {
        if validate(&data[..data.len() - k % 2]) {
            valid += 1;
        }
    }
    println!("{valid}");
}
