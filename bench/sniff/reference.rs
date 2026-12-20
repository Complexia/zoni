// The same algorithm in idiomatic Rust, written as a Rust programmer would
// port the TypeScript: usize counters and a floating-point ratio.
use std::env;

fn looks_binary(data: &[u8]) -> bool {
    let n = data.len().min(8000);
    let mut control = 0usize;
    for &c in &data[..n] {
        if c == 0 {
            return true;
        }
        if c < 9 || (c > 13 && c < 32) || c == 127 {
            control += 1;
        }
    }
    n > 0 && control as f64 / n as f64 > 0.3
}

fn hex(s: &str) -> Vec<u8> {
    let s = s.strip_prefix("hex:").unwrap_or(s);
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
}

fn main() {
    let a: Vec<String> = env::args().collect();
    let (buf, n): (Vec<u8>, u64) = (hex(&a[1]), a[2].parse().unwrap());
    let mut hits = 0u64;
    for i in 0..n {
        if looks_binary(&buf[(i % 1024) as usize..]) {
            hits += 1;
        }
    }
    println!("{hits}");
}
