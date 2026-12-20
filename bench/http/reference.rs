// The same header scanner in Rust, written the way a careful Rust
// programmer would: slices, usize indices, checked parse.
use std::env;

fn next_line(buf: &[u8], from: usize) -> Option<usize> {
    let mut i = from;
    while i + 1 < buf.len() {
        if buf[i] == 13 && buf[i + 1] == 10 {
            return Some(i + 2);
        }
        i += 1;
    }
    None
}

fn field_matches(buf: &[u8], at: usize, name: &[u8]) -> bool {
    if name.len() >= buf.len() - at {
        return false;
    }
    buf[at..at + name.len()] == *name && buf[at + name.len()] == b':'
}

fn value_start(buf: &[u8], name: &[u8]) -> Option<usize> {
    let mut line = next_line(buf, 0);
    while let Some(at) = line {
        if at >= buf.len() || buf[at] == 13 {
            return None;
        }
        if field_matches(buf, at, name) {
            let mut v = at + name.len() + 1;
            while v < buf.len() && (buf[v] == b' ' || buf[v] == b'\t') {
                v += 1;
            }
            return Some(v);
        }
        line = next_line(buf, at);
    }
    None
}

fn parse_uint(buf: &[u8]) -> Option<u64> {
    const MAX_SAFE: u64 = 9007199254740991;
    if buf.is_empty() {
        return None;
    }
    let mut n: u64 = 0;
    for &c in buf {
        if !c.is_ascii_digit() {
            return None;
        }
        let d = (c - b'0') as u64;
        if n > (MAX_SAFE - d) / 10 {
            return None;
        }
        n = n * 10 + d;
    }
    Some(n)
}

fn content_length_of(buf: &[u8], name: &[u8]) -> Option<u64> {
    let s = value_start(buf, name)?;
    let e = s + buf[s..].iter().position(|&c| c == 13).unwrap_or(buf.len() - s);
    parse_uint(&buf[s..e])
}

fn hex(s: &str) -> Vec<u8> {
    let s = s.strip_prefix("hex:").unwrap_or(s);
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
}

fn main() {
    let a: Vec<String> = env::args().collect();
    let (buf, name, n): (Vec<u8>, Vec<u8>, u64) = (hex(&a[1]), hex(&a[2]), a[3].parse().unwrap());
    let mut sum: u64 = 0;
    for i in 0..n {
        let view = &buf[..buf.len() - (i % 2) as usize];
        sum = (sum + content_length_of(view, &name).unwrap_or(0) % 1000000007) % 1000000007;
    }
    println!("{sum}");
}
