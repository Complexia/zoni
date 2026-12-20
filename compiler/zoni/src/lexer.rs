//! Tokens for the proposed `.zn` syntax.

use zoni_core::Span;

#[derive(Clone, Debug, PartialEq)]
pub enum Tok {
    Ident(String),
    Int(i128),
    Float(f64),
    Str(String),
    // Punctuation and operators.
    LParen,
    RParen,
    LBrace,
    RBrace,
    LBracket,
    RBracket,
    Comma,
    Colon,
    ColonColon,
    Semi,
    Dot,
    DotDot,
    Arrow,
    FatArrow,
    At,
    Amp,
    AmpAmp,
    Pipe,
    PipePipe,
    Caret,
    Tilde,
    Bang,
    Plus,
    Minus,
    Star,
    Slash,
    Percent,
    Shl,
    Shr,
    Eq,
    EqEq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    PlusEq,
    MinusEq,
    StarEq,
    SlashEq,
    PercentEq,
    AmpEq,
    PipeEq,
    CaretEq,
    ShlEq,
    ShrEq,
    Eof,
}

#[derive(Clone, Debug)]
pub struct Token {
    pub tok: Tok,
    pub span: Span,
}

pub fn lex(src: &str) -> Result<Vec<Token>, (Span, String)> {
    let b = src.as_bytes();
    let mut i = 0;
    let mut out = vec![];
    while i < b.len() {
        let c = b[i];
        if c.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if c == b'/' && b.get(i + 1) == Some(&b'/') {
            while i < b.len() && b[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if c == b'/' && b.get(i + 1) == Some(&b'*') {
            let start = i;
            i += 2;
            while i + 1 < b.len() && !(b[i] == b'*' && b[i + 1] == b'/') {
                i += 1;
            }
            if i + 1 >= b.len() {
                return Err((Span::new(start as u32, b.len() as u32), "unterminated comment".into()));
            }
            i += 2;
            continue;
        }
        let start = i;
        let tok = if c.is_ascii_alphabetic() || c == b'_' {
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                i += 1;
            }
            Tok::Ident(src[start..i].to_string())
        } else if c.is_ascii_digit() {
            let mut is_float = false;
            if c == b'0' && matches!(b.get(i + 1), Some(b'x') | Some(b'b')) {
                let radix = if b[i + 1] == b'x' { 16 } else { 2 };
                i += 2;
                let ds = i;
                while i < b.len() && (b[i].is_ascii_hexdigit() || b[i] == b'_') {
                    i += 1;
                }
                let digits: String = src[ds..i].chars().filter(|c| *c != '_').collect();
                let v = i128::from_str_radix(&digits, radix).map_err(|e| (Span::new(start as u32, i as u32), e.to_string()))?;
                out.push(Token { tok: Tok::Int(v), span: Span::new(start as u32, i as u32) });
                continue;
            }
            while i < b.len() && (b[i].is_ascii_digit() || b[i] == b'_') {
                i += 1;
            }
            if i + 1 < b.len() && b[i] == b'.' && b[i + 1].is_ascii_digit() {
                is_float = true;
                i += 1;
                while i < b.len() && (b[i].is_ascii_digit() || b[i] == b'_') {
                    i += 1;
                }
            }
            let text: String = src[start..i].chars().filter(|c| *c != '_').collect();
            if is_float {
                Tok::Float(text.parse().unwrap())
            } else {
                Tok::Int(text.parse().map_err(|_| (Span::new(start as u32, i as u32), "integer literal too large".to_string()))?)
            }
        } else if c == b'"' {
            i += 1;
            while i < b.len() && b[i] != b'"' {
                i += 1;
            }
            i += 1;
            Tok::Str(src[start + 1..i - 1].to_string())
        } else {
            let two = if i + 1 < b.len() { &src[i..i + 2] } else { "" };
            let three = if i + 2 < b.len() { &src[i..i + 3] } else { "" };
            let (t, n) = match three {
                "<<=" => (Tok::ShlEq, 3),
                ">>=" => (Tok::ShrEq, 3),
                _ => match two {
                    "::" => (Tok::ColonColon, 2),
                    ".." => (Tok::DotDot, 2),
                    "->" => (Tok::Arrow, 2),
                    "=>" => (Tok::FatArrow, 2),
                    "&&" => (Tok::AmpAmp, 2),
                    "||" => (Tok::PipePipe, 2),
                    "<<" => (Tok::Shl, 2),
                    ">>" => (Tok::Shr, 2),
                    "==" => (Tok::EqEq, 2),
                    "!=" => (Tok::Ne, 2),
                    "<=" => (Tok::Le, 2),
                    ">=" => (Tok::Ge, 2),
                    "+=" => (Tok::PlusEq, 2),
                    "-=" => (Tok::MinusEq, 2),
                    "*=" => (Tok::StarEq, 2),
                    "/=" => (Tok::SlashEq, 2),
                    "%=" => (Tok::PercentEq, 2),
                    "&=" => (Tok::AmpEq, 2),
                    "|=" => (Tok::PipeEq, 2),
                    "^=" => (Tok::CaretEq, 2),
                    _ => {
                        let t = match c {
                            b'(' => Tok::LParen,
                            b')' => Tok::RParen,
                            b'{' => Tok::LBrace,
                            b'}' => Tok::RBrace,
                            b'[' => Tok::LBracket,
                            b']' => Tok::RBracket,
                            b',' => Tok::Comma,
                            b':' => Tok::Colon,
                            b';' => Tok::Semi,
                            b'.' => Tok::Dot,
                            b'@' => Tok::At,
                            b'&' => Tok::Amp,
                            b'|' => Tok::Pipe,
                            b'^' => Tok::Caret,
                            b'~' => Tok::Tilde,
                            b'!' => Tok::Bang,
                            b'+' => Tok::Plus,
                            b'-' => Tok::Minus,
                            b'*' => Tok::Star,
                            b'/' => Tok::Slash,
                            b'%' => Tok::Percent,
                            b'=' => Tok::Eq,
                            b'<' => Tok::Lt,
                            b'>' => Tok::Gt,
                            _ => {
                                return Err((
                                    Span::new(start as u32, start as u32 + 1),
                                    format!("unexpected character `{}`", src[start..].chars().next().unwrap()),
                                ));
                            }
                        };
                        (t, 1)
                    }
                },
            };
            i += n;
            t
        };
        out.push(Token { tok, span: Span::new(start as u32, i as u32) });
    }
    out.push(Token { tok: Tok::Eof, span: Span::new(b.len() as u32, b.len() as u32) });
    Ok(out)
}
