//! A Z3 process driven over SMT-LIB 2 on stdin and stdout.

use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

pub struct Z3 {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    /// Everything sent, for `--smt` dumps.
    pub transcript: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sat {
    Sat,
    Unsat,
    Unknown,
}

/// Locate the solver: `$ZONI_Z3`, then `z3` on `PATH`.
pub fn find() -> Option<String> {
    if let Ok(p) = std::env::var("ZONI_Z3") {
        if !p.is_empty() {
            return Some(p);
        }
    }
    let path = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path) {
        let c = dir.join("z3");
        if c.is_file() {
            return Some(c.display().to_string());
        }
    }
    None
}

impl Z3 {
    pub fn start(path: &str, timeout_ms: u32) -> std::io::Result<Z3> {
        let mut child = Command::new(path).args(["-in", "-smt2"]).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn()?;
        let stdin = child.stdin.take().unwrap();
        let stdout = BufReader::new(child.stdout.take().unwrap());
        let mut z = Z3 { child, stdin, stdout, transcript: String::new() };
        z.send("(set-option :print-success false)");
        z.send("(set-option :produce-models true)");
        z.send(&format!("(set-option :timeout {timeout_ms})"));
        z.send("(set-logic ALL)");
        Ok(z)
    }

    pub fn send(&mut self, cmd: &str) {
        self.transcript.push_str(cmd);
        self.transcript.push('\n');
        let _ = writeln!(self.stdin, "{cmd}");
    }

    pub fn check(&mut self) -> Sat {
        self.send("(check-sat)");
        let _ = self.stdin.flush();
        match self.read_sexpr().trim() {
            "sat" => Sat::Sat,
            "unsat" => Sat::Unsat,
            _ => Sat::Unknown,
        }
    }

    /// `(get-value (t1 t2 ..))`, returning the printed value of each term.
    pub fn values(&mut self, terms: &[String]) -> Vec<String> {
        if terms.is_empty() {
            return vec![];
        }
        self.send(&format!("(get-value ({}))", terms.join(" ")));
        let _ = self.stdin.flush();
        let out = self.read_sexpr();
        parse_values(&out, terms.len())
    }

    /// Read one balanced s-expression or atom.
    fn read_sexpr(&mut self) -> String {
        let mut buf = String::new();
        let mut depth = 0i32;
        let mut started = false;
        loop {
            let mut line = String::new();
            match self.stdout.read_line(&mut line) {
                Ok(0) | Err(_) => return buf,
                Ok(_) => {}
            }
            for c in line.chars() {
                match c {
                    '(' => {
                        depth += 1;
                        started = true;
                    }
                    ')' => depth -= 1,
                    c if !c.is_whitespace() => started = true,
                    _ => {}
                }
            }
            buf.push_str(&line);
            if started && depth <= 0 {
                return buf;
            }
        }
    }
}

impl Drop for Z3 {
    fn drop(&mut self) {
        let _ = writeln!(self.stdin, "(exit)");
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Split `((t1 v1) (t2 v2) ..)` into the printed values.
fn parse_values(s: &str, n: usize) -> Vec<String> {
    let s = s.trim();
    let inner = s.strip_prefix('(').and_then(|s| s.strip_suffix(')')).unwrap_or(s);
    let mut out = vec![];
    let mut depth = 0;
    let mut cur = String::new();
    for c in inner.chars() {
        match c {
            '(' => {
                depth += 1;
                if depth > 1 {
                    cur.push(c);
                }
            }
            ')' => {
                depth -= 1;
                if depth == 0 {
                    out.push(std::mem::take(&mut cur));
                } else {
                    cur.push(c);
                }
            }
            _ if depth >= 1 => cur.push(c),
            _ => {}
        }
    }
    // Each pair is `term value`; the value is the last top-level item.
    out.into_iter()
        .map(|pair| last_item(pair.trim()))
        .chain(std::iter::repeat(String::new()))
        .take(n)
        .collect()
}

fn last_item(s: &str) -> String {
    let s = s.trim();
    if let Some(stripped) = s.strip_suffix(')') {
        // Find the matching '(' for the final parenthesised item.
        let mut depth = 0;
        for (i, c) in s.char_indices().rev() {
            match c {
                ')' => depth += 1,
                '(' => {
                    depth -= 1;
                    if depth == 0 {
                        let _ = stripped;
                        return s[i..].to_string();
                    }
                }
                _ => {}
            }
        }
        s.to_string()
    } else {
        s.rsplit(char::is_whitespace).next().unwrap_or("").to_string()
    }
}

/// Parse a Z3 integer value: `5`, `(- 5)`.
pub fn parse_int(s: &str) -> Option<i128> {
    let s = s.trim();
    if let Some(inner) = s.strip_prefix("(-").and_then(|r| r.strip_suffix(')')) {
        return inner.trim().parse::<i128>().ok().map(|v| -v);
    }
    s.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values() {
        let v = parse_values("((x 5)\n (y (- 3))\n (b true))", 3);
        assert_eq!(v, vec!["5", "(- 3)", "true"]);
        assert_eq!(parse_int("(- 3)"), Some(-3));
        let v = parse_values("(((select a 0) 7))", 1);
        assert_eq!(v, vec!["7"]);
    }
}
