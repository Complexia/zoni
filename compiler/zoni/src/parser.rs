//! Recursive-descent parser for `.zn`. Semicolons are optional.

use zoni_core::Span;

use crate::ast::*;
use crate::lexer::{Tok, Token};

pub struct Parser {
    toks: Vec<Token>,
    pos: usize,
}

pub type PResult<T> = Result<T, (Span, String)>;

const CLAUSE_WORDS: &[&str] = &["requires", "ensures", "effects", "allocations", "panics", "invariant", "decreases"];

impl Parser {
    pub fn new(toks: Vec<Token>) -> Parser {
        Parser { toks, pos: 0 }
    }

    fn peek(&self) -> &Tok {
        &self.toks[self.pos].tok
    }
    fn peek_at(&self, k: usize) -> &Tok {
        &self.toks[(self.pos + k).min(self.toks.len() - 1)].tok
    }
    fn span(&self) -> Span {
        self.toks[self.pos].span
    }
    fn prev_span(&self) -> Span {
        self.toks[self.pos.saturating_sub(1)].span
    }
    fn bump(&mut self) -> Token {
        let t = self.toks[self.pos].clone();
        if self.pos < self.toks.len() - 1 {
            self.pos += 1;
        }
        t
    }
    fn is(&self, t: &Tok) -> bool {
        self.peek() == t
    }
    fn is_word(&self, w: &str) -> bool {
        matches!(self.peek(), Tok::Ident(s) if s == w)
    }
    fn eat(&mut self, t: &Tok) -> bool {
        if self.is(t) {
            self.bump();
            true
        } else {
            false
        }
    }
    fn eat_word(&mut self, w: &str) -> bool {
        if self.is_word(w) {
            self.bump();
            true
        } else {
            false
        }
    }
    fn expect(&mut self, t: Tok, what: &str) -> PResult<Span> {
        if self.is(&t) {
            Ok(self.bump().span)
        } else {
            Err((self.span(), format!("expected {what}, found {}", describe(self.peek()))))
        }
    }
    fn ident(&mut self, what: &str) -> PResult<(String, Span)> {
        match self.peek().clone() {
            Tok::Ident(s) => {
                let sp = self.bump().span;
                Ok((s, sp))
            }
            other => Err((self.span(), format!("expected {what}, found {}", describe(&other)))),
        }
    }

    pub fn file(&mut self) -> PResult<File> {
        let mut items = vec![];
        let mut attrs = vec![];
        while !self.is(&Tok::Eof) {
            if self.eat(&Tok::At) {
                let (a, _) = self.ident("an attribute")?;
                let mut text = a;
                if self.eat(&Tok::LParen) {
                    let mut depth = 1;
                    text.push('(');
                    while depth > 0 && !self.is(&Tok::Eof) {
                        let t = self.bump().tok;
                        match t {
                            Tok::LParen => depth += 1,
                            Tok::RParen => depth -= 1,
                            _ => {}
                        }
                        if depth > 0 {
                            text.push_str(&tok_text(&t));
                        }
                    }
                    text.push(')');
                }
                attrs.push(text);
                continue;
            }
            let start = self.span();
            let public = self.eat_word("pub");
            if self.eat_word("struct") {
                let (name, _) = self.ident("a struct name")?;
                self.expect(Tok::LBrace, "`{`")?;
                let mut fields = vec![];
                while !self.is(&Tok::RBrace) {
                    let (f, fs) = self.ident("a field name")?;
                    self.expect(Tok::Colon, "`:`")?;
                    let t = self.ty()?;
                    fields.push((f, t, fs));
                    if !self.eat(&Tok::Comma) {
                        self.eat(&Tok::Semi);
                    }
                }
                self.bump();
                items.push(Item::Struct(StructItem { name, fields, attrs: std::mem::take(&mut attrs), span: start.to(self.prev_span()) }));
            } else if self.eat_word("enum") {
                let (name, _) = self.ident("an enum name")?;
                self.expect(Tok::LBrace, "`{`")?;
                let mut variants = vec![];
                while !self.is(&Tok::RBrace) {
                    variants.push(self.ident("a variant name")?);
                    self.eat(&Tok::Comma);
                }
                self.bump();
                items.push(Item::Enum(EnumItem { name, variants, span: start.to(self.prev_span()) }));
            } else if self.eat_word("type") {
                let (name, _) = self.ident("a type name")?;
                self.expect(Tok::Eq, "`=`")?;
                let ty = self.ty()?;
                self.eat(&Tok::Semi);
                items.push(Item::Type(TypeAlias { name, ty, span: start.to(self.prev_span()) }));
            } else if self.eat_word("const") {
                let (name, _) = self.ident("a constant name")?;
                self.expect(Tok::Colon, "`:`")?;
                let ty = self.ty()?;
                self.expect(Tok::Eq, "`=`")?;
                let value = self.expr()?;
                self.eat(&Tok::Semi);
                items.push(Item::Const(ConstItem { name, ty, value, span: start.to(self.prev_span()) }));
            } else if self.eat_word("fn") {
                items.push(Item::Fn(self.function(public, start)?));
                attrs.clear();
            } else if self.is_word("static_assert") {
                // Compile-time assertions are checked by a later version.
                self.bump();
                self.expect(Tok::LParen, "`(`")?;
                let mut depth = 1;
                while depth > 0 && !self.is(&Tok::Eof) {
                    match self.bump().tok {
                        Tok::LParen => depth += 1,
                        Tok::RParen => depth -= 1,
                        _ => {}
                    }
                }
            } else {
                return Err((self.span(), format!("expected an item (`fn`, `struct`, `enum`, `type`, `const`), found {}", describe(self.peek()))));
            }
        }
        Ok(File { items })
    }

    fn function(&mut self, public: bool, start: Span) -> PResult<FnItem> {
        let (name, _) = self.ident("a function name")?;
        self.expect(Tok::LParen, "`(`")?;
        let mut params = vec![];
        while !self.is(&Tok::RParen) {
            let (pname, ps) = self.ident("a parameter name")?;
            self.expect(Tok::Colon, "`:`")?;
            let mut mutable_ref = false;
            let mut shared_ref = false;
            if self.is(&Tok::Amp) && self.peek_at(1) == &Tok::Ident("mut".into()) {
                self.bump();
                self.bump();
                mutable_ref = true;
            } else if self.is(&Tok::Amp) && self.peek_at(1) != &Tok::LBracket {
                self.bump();
                shared_ref = true;
            }
            let ty = self.ty()?;
            params.push(Param { name: pname, mutable_ref, shared_ref, ty, span: ps.to(self.prev_span()) });
            if !self.eat(&Tok::Comma) {
                break;
            }
        }
        self.expect(Tok::RParen, "`)`")?;
        let ret = if self.eat(&Tok::Arrow) { Some(self.ty()?) } else { None };
        let mut clauses = vec![];
        loop {
            let s = self.span();
            if self.eat_word("requires") {
                clauses.push(Clause::Requires(self.expr_ns()?));
            } else if self.eat_word("ensures") {
                clauses.push(Clause::Ensures(self.expr_ns()?));
            } else if self.eat_word("effects") {
                self.expect(Tok::LBrace, "`{`")?;
                let mut effs = vec![];
                while !self.is(&Tok::RBrace) {
                    let (e, es) = self.ident("an effect")?;
                    let arg = if self.eat(&Tok::LParen) {
                        let a = self.expr()?;
                        self.expect(Tok::RParen, "`)`")?;
                        Some(a)
                    } else {
                        None
                    };
                    effs.push((e, arg, es));
                    self.eat(&Tok::Comma);
                }
                self.bump();
                clauses.push(Clause::Effects(effs, s.to(self.prev_span())));
            } else if self.eat_word("allocations") {
                match self.bump().tok {
                    Tok::Int(n) => clauses.push(Clause::Allocations(n as u64, s.to(self.prev_span()))),
                    _ => return Err((self.prev_span(), "`allocations` needs a whole number".into())),
                }
            } else if self.eat_word("panics") {
                if !self.eat_word("never") {
                    return Err((self.span(), "expected `never` after `panics`".into()));
                }
                clauses.push(Clause::PanicsNever(s.to(self.prev_span())));
            } else if self.is_word("decreases") {
                let dec = self.measure()?;
                clauses.push(Clause::Decreases(dec, s.to(self.prev_span())));
            } else {
                break;
            }
        }
        let body = self.block()?;
        Ok(FnItem { name, public, params, ret, clauses, body, span: start.to(self.prev_span()) })
    }

    fn ty(&mut self) -> PResult<TypeExpr> {
        let s = self.span();
        if self.eat(&Tok::Amp) {
            self.eat_word("mut");
            if self.eat(&Tok::LBracket) {
                let inner = self.ty()?;
                self.expect(Tok::RBracket, "`]`")?;
                return Ok(TypeExpr::Slice(Box::new(inner), s.to(self.prev_span())));
            }
            return Err((self.span(), "only slice references (`&[T]`) are supported as types; use `&mut T` for parameters".into()));
        }
        if self.eat(&Tok::LParen) {
            self.expect(Tok::RParen, "`)`")?;
            return Ok(TypeExpr::Unit(s.to(self.prev_span())));
        }
        let (name, ns) = self.ident("a type")?;
        if self.eat(&Tok::Lt) {
            let mut args = vec![];
            loop {
                args.push(self.ty()?);
                if !self.eat(&Tok::Comma) {
                    break;
                }
            }
            self.expect(Tok::Gt, "`>`")?;
            return Ok(TypeExpr::Generic(name, args, ns.to(self.prev_span())));
        }
        Ok(TypeExpr::Named(name, ns))
    }

    fn block(&mut self) -> PResult<Block> {
        self.expect(Tok::LBrace, "`{`")?;
        let mut out = vec![];
        while !self.is(&Tok::RBrace) {
            if self.is(&Tok::Eof) {
                return Err((self.span(), "unclosed block".into()));
            }
            if self.eat(&Tok::Semi) {
                continue;
            }
            out.push(self.stmt()?);
        }
        self.bump();
        Ok(out)
    }

    fn invariants(&mut self) -> PResult<Vec<Expr>> {
        let mut inv = vec![];
        while self.eat_word("invariant") {
            inv.push(self.expr_ns()?);
        }
        Ok(inv)
    }

    /// `decreases e1, e2, ..` (lexicographic), or nothing.
    fn measure(&mut self) -> PResult<Vec<Expr>> {
        let mut dec = vec![];
        if self.eat_word("decreases") {
            dec.push(self.expr_ns()?);
            while self.eat(&Tok::Comma) {
                dec.push(self.expr_ns()?);
            }
        }
        Ok(dec)
    }

    fn stmt(&mut self) -> PResult<Stmt> {
        let s = self.span();
        let kind = if self.eat_word("let") {
            let mutable = self.eat_word("mut");
            let (name, _) = self.ident("a variable name")?;
            let ty = if self.eat(&Tok::Colon) { Some(self.ty()?) } else { None };
            self.expect(Tok::Eq, "`=`")?;
            let init = self.expr()?;
            StmtKind::Let { name, mutable, ty, init }
        } else if self.is_word("if") {
            return self.if_stmt();
        } else if self.eat_word("while") {
            let cond = self.expr_ns()?;
            let mut inv = self.invariants()?;
            let dec = self.measure()?;
            inv.extend(self.invariants()?);
            let body = self.block()?;
            StmtKind::While { cond, inv, dec, body }
        } else if self.eat_word("for") {
            let (var, _) = self.ident("a loop variable")?;
            if !self.eat_word("in") {
                return Err((self.span(), "expected `in`".into()));
            }
            let lo = self.expr_bin(0, true)?;
            self.expect(Tok::DotDot, "`..`")?;
            let hi = self.expr_ns()?;
            let inv = self.invariants()?;
            let body = self.block()?;
            StmtKind::For { var, lo, hi, inv, body }
        } else if self.eat_word("return") {
            if self.is(&Tok::RBrace) || self.is(&Tok::Semi) {
                StmtKind::Return(None)
            } else {
                StmtKind::Return(Some(self.expr()?))
            }
        } else if self.eat_word("break") {
            StmtKind::Break
        } else if self.eat_word("continue") {
            StmtKind::Continue
        } else {
            let e = self.expr()?;
            let op = match self.peek() {
                Tok::Eq => Some(None),
                Tok::PlusEq => Some(Some(BinOp::Add)),
                Tok::MinusEq => Some(Some(BinOp::Sub)),
                Tok::StarEq => Some(Some(BinOp::Mul)),
                Tok::SlashEq => Some(Some(BinOp::Div)),
                Tok::PercentEq => Some(Some(BinOp::Rem)),
                Tok::AmpEq => Some(Some(BinOp::BitAnd)),
                Tok::PipeEq => Some(Some(BinOp::BitOr)),
                Tok::CaretEq => Some(Some(BinOp::BitXor)),
                Tok::ShlEq => Some(Some(BinOp::Shl)),
                Tok::ShrEq => Some(Some(BinOp::Shr)),
                _ => None,
            };
            match op {
                Some(op) => {
                    self.bump();
                    let value = self.expr()?;
                    StmtKind::Assign { target: e, op, value }
                }
                None => StmtKind::Expr(e),
            }
        };
        self.eat(&Tok::Semi);
        Ok(Stmt { kind, span: s.to(self.prev_span()) })
    }

    fn if_stmt(&mut self) -> PResult<Stmt> {
        let s = self.span();
        self.bump();
        let cond = self.expr_ns()?;
        let then_ = self.block()?;
        let else_ = if self.eat_word("else") {
            if self.is_word("if") { vec![self.if_stmt()?] } else { self.block()? }
        } else {
            vec![]
        };
        Ok(Stmt { kind: StmtKind::If { cond, then_, else_ }, span: s.to(self.prev_span()) })
    }

    pub fn expr(&mut self) -> PResult<Expr> {
        self.expr_bin(0, false)
    }
    /// An expression where `Name {` does not start a struct literal.
    fn expr_ns(&mut self) -> PResult<Expr> {
        self.expr_bin(0, true)
    }

    fn binop(&self) -> Option<(BinOp, u8, bool)> {
        // (op, precedence, right-associative)
        Some(match self.peek() {
            Tok::Ident(w) if w == "implies" => (BinOp::Implies, 1, true),
            Tok::Ident(w) if w == "iff" => (BinOp::Iff, 1, false),
            Tok::Ident(w) if w == "or" => (BinOp::Or, 2, false),
            Tok::PipePipe => (BinOp::Or, 2, false),
            Tok::Ident(w) if w == "and" => (BinOp::And, 3, false),
            Tok::AmpAmp => (BinOp::And, 3, false),
            Tok::EqEq => (BinOp::Eq, 4, false),
            Tok::Ne => (BinOp::Ne, 4, false),
            Tok::Lt => (BinOp::Lt, 4, false),
            Tok::Le => (BinOp::Le, 4, false),
            Tok::Gt => (BinOp::Gt, 4, false),
            Tok::Ge => (BinOp::Ge, 4, false),
            Tok::Pipe => (BinOp::BitOr, 5, false),
            Tok::Caret => (BinOp::BitXor, 6, false),
            Tok::Amp => (BinOp::BitAnd, 7, false),
            Tok::Shl => (BinOp::Shl, 8, false),
            Tok::Shr => (BinOp::Shr, 8, false),
            Tok::Plus => (BinOp::Add, 9, false),
            Tok::Minus => (BinOp::Sub, 9, false),
            Tok::Star => (BinOp::Mul, 10, false),
            Tok::Slash => (BinOp::Div, 10, false),
            Tok::Percent => (BinOp::Rem, 10, false),
            _ => return None,
        })
    }

    fn expr_bin(&mut self, min: u8, ns: bool) -> PResult<Expr> {
        let mut lhs = self.unary(ns)?;
        while let Some((op, prec, right)) = self.binop() {
            if prec < min {
                break;
            }
            self.bump();
            let next = if right { prec } else { prec + 1 };
            let rhs = self.expr_bin(next, ns)?;
            let span = lhs.span.to(rhs.span);
            lhs = Expr { kind: ExprKind::Binary(op, Box::new(lhs), Box::new(rhs)), span };
        }
        Ok(lhs)
    }

    fn unary(&mut self, ns: bool) -> PResult<Expr> {
        let s = self.span();
        let op = match self.peek() {
            Tok::Minus => Some(UnOp::Neg),
            Tok::Bang => Some(UnOp::Not),
            Tok::Tilde => Some(UnOp::BitNot),
            Tok::Ident(w) if w == "not" => Some(UnOp::Not),
            _ => None,
        };
        if let Some(op) = op {
            self.bump();
            let e = self.unary(ns)?;
            let span = s.to(e.span);
            return Ok(Expr { kind: ExprKind::Unary(op, Box::new(e)), span });
        }
        if self.eat(&Tok::Amp) {
            let m = self.eat_word("mut");
            let e = self.unary(ns)?;
            let span = s.to(e.span);
            return Ok(Expr { kind: ExprKind::Ref(m, Box::new(e)), span });
        }
        let mut e = self.postfix(ns)?;
        while self.eat_word("as") {
            let t = self.ty()?;
            let span = e.span.to(t.span());
            e = Expr { kind: ExprKind::Cast(Box::new(e), t), span };
        }
        Ok(e)
    }

    fn postfix(&mut self, ns: bool) -> PResult<Expr> {
        let mut e = self.primary(ns)?;
        loop {
            if self.eat(&Tok::LParen) {
                let args = self.args()?;
                let span = e.span.to(self.prev_span());
                e = Expr { kind: ExprKind::Call(Box::new(e), args), span };
            } else if self.is(&Tok::Dot) || self.is(&Tok::ColonColon) {
                self.bump();
                let name = match self.peek().clone() {
                    Tok::Ident(s) => {
                        self.bump();
                        s
                    }
                    Tok::Int(i) => {
                        self.bump();
                        i.to_string()
                    }
                    other => return Err((self.span(), format!("expected a field or method name, found {}", describe(&other)))),
                };
                if self.eat(&Tok::LParen) {
                    let args = self.args()?;
                    let span = e.span.to(self.prev_span());
                    e = Expr { kind: ExprKind::Method(Box::new(e), name, args), span };
                } else {
                    let span = e.span.to(self.prev_span());
                    e = Expr { kind: ExprKind::Path(Box::new(e), name), span };
                }
            } else if self.eat(&Tok::LBracket) {
                let i = self.expr()?;
                if self.eat(&Tok::DotDot) {
                    let hi = self.expr()?;
                    self.expect(Tok::RBracket, "`]`")?;
                    let span = e.span.to(self.prev_span());
                    e = Expr { kind: ExprKind::Method(Box::new(e), "subslice".into(), vec![i, hi]), span };
                    continue;
                }
                self.expect(Tok::RBracket, "`]`")?;
                let span = e.span.to(self.prev_span());
                e = Expr { kind: ExprKind::Index(Box::new(e), Box::new(i)), span };
            } else {
                break;
            }
        }
        Ok(e)
    }

    fn args(&mut self) -> PResult<Vec<Expr>> {
        let mut args = vec![];
        while !self.is(&Tok::RParen) {
            args.push(self.expr()?);
            if !self.eat(&Tok::Comma) {
                break;
            }
        }
        self.expect(Tok::RParen, "`)`")?;
        Ok(args)
    }

    fn primary(&mut self, ns: bool) -> PResult<Expr> {
        let s = self.span();
        let t = self.peek().clone();
        let kind = match t {
            Tok::Int(v) => {
                self.bump();
                ExprKind::Int(v)
            }
            Tok::Float(v) => {
                self.bump();
                ExprKind::Float(v)
            }
            Tok::LParen => {
                self.bump();
                if self.eat(&Tok::RParen) {
                    ExprKind::Unit
                } else {
                    let e = self.expr()?;
                    self.expect(Tok::RParen, "`)`")?;
                    return Ok(Expr { kind: e.kind, span: s.to(self.prev_span()) });
                }
            }
            Tok::Ident(w) if w == "true" || w == "false" => {
                self.bump();
                ExprKind::Bool(w == "true")
            }
            Tok::Ident(w) if w == "if" => {
                self.bump();
                let c = self.expr_ns()?;
                self.expect(Tok::LBrace, "`{`")?;
                let a = self.expr()?;
                self.expect(Tok::RBrace, "`}`")?;
                if !self.eat_word("else") {
                    return Err((self.span(), "an `if` expression needs an `else`".into()));
                }
                self.expect(Tok::LBrace, "`{`")?;
                let b = self.expr()?;
                self.expect(Tok::RBrace, "`}`")?;
                ExprKind::If(Box::new(c), Box::new(a), Box::new(b))
            }
            Tok::Ident(w) if CLAUSE_WORDS.contains(&w.as_str()) => {
                return Err((s, format!("`{w}` is a contract keyword and cannot start an expression")));
            }
            Tok::Ident(w) => {
                self.bump();
                let starts_upper = w.chars().next().is_some_and(|c| c.is_ascii_uppercase());
                if !ns && starts_upper && self.is(&Tok::LBrace) {
                    self.bump();
                    let mut fields = vec![];
                    while !self.is(&Tok::RBrace) {
                        let (f, fs) = self.ident("a field name")?;
                        self.expect(Tok::Colon, "`:`")?;
                        let v = self.expr()?;
                        fields.push((f, v, fs));
                        if !self.eat(&Tok::Comma) {
                            break;
                        }
                    }
                    self.expect(Tok::RBrace, "`}`")?;
                    ExprKind::StructLit(w, fields)
                } else {
                    ExprKind::Name(w)
                }
            }
            other => return Err((s, format!("expected an expression, found {}", describe(&other)))),
        };
        Ok(Expr { kind, span: s.to(self.prev_span()) })
    }
}

fn tok_text(t: &Tok) -> String {
    match t {
        Tok::Ident(s) => s.clone(),
        Tok::Int(i) => i.to_string(),
        Tok::Comma => ", ".into(),
        Tok::LParen => "(".into(),
        Tok::RParen => ")".into(),
        _ => String::new(),
    }
}

fn describe(t: &Tok) -> String {
    match t {
        Tok::Ident(s) => format!("`{s}`"),
        Tok::Int(i) => format!("`{i}`"),
        Tok::Float(f) => format!("`{f}`"),
        Tok::Str(_) => "a string".into(),
        Tok::Eof => "the end of the file".into(),
        other => format!("`{}`", sym(other)),
    }
}

fn sym(t: &Tok) -> &'static str {
    match t {
        Tok::LParen => "(",
        Tok::RParen => ")",
        Tok::LBrace => "{",
        Tok::RBrace => "}",
        Tok::LBracket => "[",
        Tok::RBracket => "]",
        Tok::Comma => ",",
        Tok::Colon => ":",
        Tok::ColonColon => "::",
        Tok::Semi => ";",
        Tok::Dot => ".",
        Tok::DotDot => "..",
        Tok::Arrow => "->",
        Tok::FatArrow => "=>",
        Tok::Eq => "=",
        _ => "operator",
    }
}
