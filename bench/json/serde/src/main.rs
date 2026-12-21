// serde_json deserializing into `IgnoredAny` as a validator, in the same
// harness as bench/json/reference.rs:
//
//   bench-json-serde slice FILE N   serde_json::from_slice
//   bench-json-serde str FILE N     std::str::from_utf8, then serde_json::from_str
//   bench-json-serde --check MODE   corpus lines on stdin, as reference.rs
//
// `from_slice` skips the bytes of an ignored string without checking that
// they are UTF-8, so it accepts texts the other validators reject (see
// README.md). Checking the whole input with `str::from_utf8` first gives the
// same acceptance. The recursion limit (128) is disabled in both, since one
// benchmark input nests 201 levels deep.
use serde::de::{Deserialize, IgnoredAny};
use std::{env, fs};

fn valid_slice(data: &[u8]) -> bool {
    let mut de = serde_json::Deserializer::from_slice(data);
    de.disable_recursion_limit();
    IgnoredAny::deserialize(&mut de).is_ok() && de.end().is_ok()
}

fn valid_str(data: &[u8]) -> bool {
    let Ok(text) = std::str::from_utf8(data) else { return false };
    let mut de = serde_json::Deserializer::from_str(text);
    de.disable_recursion_limit();
    IgnoredAny::deserialize(&mut de).is_ok() && de.end().is_ok()
}

fn main() {
    let a: Vec<String> = env::args().collect();
    let valid = if a[2] == "str" || a[1] == "str" { valid_str } else { valid_slice };
    if a[1] == "--check" {
        for line in std::io::stdin().lines() {
            let line = line.unwrap();
            let h = line.split('\t').nth(1).unwrap().trim_start_matches("hex:");
            let b: Vec<u8> = (0..h.len()).step_by(2).map(|i| u8::from_str_radix(&h[i..i + 2], 16).unwrap()).collect();
            println!("{}", valid(&b));
        }
        return;
    }
    let data = fs::read(&a[2]).unwrap();
    let n: usize = a[3].parse().unwrap();
    let mut count = 0;
    for k in 0..n {
        if valid(&data[..data.len() - k % 2]) {
            count += 1;
        }
    }
    println!("{count}");
}
