//! A readable text form of Core, used by `zoni core` and in evidence reports.

use crate::ir::*;
use crate::ty::Ty;

pub fn module_to_string(m: &Module) -> String {
    let mut p = Printer { m, f: None, out: String::new(), indent: 0 };
    for s in &m.structs {
        p.line(&format!("struct {} {{", s.name));
        for (n, t) in &s.fields {
            p.line(&format!("    {n}: {},", p.ty(t)));
        }
        p.line("}");
    }
    for f in &m.functions {
        p.function(f);
        p.out.push('\n');
    }
    p.out
}

pub fn function_to_string(m: &Module, f: &Function) -> String {
    let mut p = Printer { m, f: None, out: String::new(), indent: 0 };
    p.function(f);
    p.out
}

pub fn expr_to_string(m: &Module, f: &Function, e: &Expr) -> String {
    let p = Printer { m, f: Some(f), out: String::new(), indent: 0 };
    p.expr(e)
}

struct Printer<'a> {
    m: &'a Module,
    f: Option<&'a Function>,
    out: String,
    indent: usize,
}

impl<'a> Printer<'a> {
    fn line(&mut self, s: &str) {
        for _ in 0..self.indent {
            self.out.push_str("    ");
        }
        self.out.push_str(s);
        self.out.push('\n');
    }

    fn ty(&self, t: &Ty) -> String {
        match t {
            Ty::Struct(i) => self.m.structs.get(*i as usize).map(|s| s.name.clone()).unwrap_or_else(|| t.to_string()),
            Ty::Slice(t) => format!("&[{}]", self.ty(t)),
            Ty::Option(t) => format!("Option<{}>", self.ty(t)),
            Ty::Vec(t) => format!("Vec<{}>", self.ty(t)),
            _ => t.to_string(),
        }
    }

    fn var(&self, v: VarId) -> String {
        let f = self.f.unwrap();
        let l = &f.locals[v as usize];
        // Disambiguate shadowed names.
        let dup = f.locals.iter().filter(|o| o.name == l.name).count() > 1;
        if dup { format!("{}#{v}", l.name) } else { l.name.clone() }
    }

    fn function(&mut self, f: &'a Function) {
        self.f = Some(f);
        let params: Vec<String> = f
            .params
            .iter()
            .enumerate()
            .map(|(i, &p)| {
                let m = if f.mode(i) == ParamMode::InOut { "&mut " } else { "" };
                format!("{}: {m}{}", self.var(p), self.ty(&f.locals[p as usize].ty))
            })
            .collect();
        let vis = if f.exported { "pub " } else { "" };
        let origin = match f.origin {
            Origin::TypeScript => " // from TypeScript",
            Origin::Zoni => "",
            Origin::Synthetic => " // synthetic",
        };
        self.line(&format!("{vis}fn {}({}) -> {}{origin}", f.name, params.join(", "), self.ty(&f.ret)));
        let c = &f.contract;
        for r in &c.requires {
            let s = format!("requires {}", self.expr(r));
            self.line(&s);
        }
        for r in &c.ensures {
            let s = format!("ensures {}", self.expr(r));
            self.line(&s);
        }
        if !c.decreases.is_empty() {
            let s = format!("decreases {}", c.decreases.iter().map(|d| self.expr(d)).collect::<Vec<_>>().join(", "));
            self.line(&s);
        }
        if let Some(effs) = &c.effects {
            let names: Vec<String> = effs.iter().map(|e| f.effect_name(e)).collect();
            self.line(&format!("effects {{ {} }}", names.join(", ")));
        }
        if let Some(n) = c.allocations {
            self.line(&format!("allocations {n}"));
        }
        if c.panics_never {
            self.line("panics never");
        }
        self.line("{");
        self.indent += 1;
        self.block(&f.body);
        self.indent -= 1;
        self.line("}");
    }

    fn block(&mut self, b: &Block) {
        for s in b {
            self.stmt(s);
        }
    }

    fn stmt(&mut self, s: &Stmt) {
        match &s.kind {
            StmtKind::Let { var, init } => {
                let f = self.f.unwrap();
                let l = &f.locals[*var as usize];
                let line = format!(
                    "let {}{}: {} = {}",
                    if l.mutable { "mut " } else { "" },
                    self.var(*var),
                    self.ty(&l.ty),
                    self.expr(init)
                );
                self.line(&line);
            }
            StmtKind::Assign { var, value } => {
                let line = format!("{} = {}", self.var(*var), self.expr(value));
                self.line(&line);
            }
            StmtKind::AssignField { var, path, value } => {
                let f = self.f.unwrap();
                let mut t = f.locals[*var as usize].ty.clone();
                let mut name = self.var(*var);
                for &i in path {
                    if let Ty::Struct(sid) = t {
                        let (n, ft) = &self.m.structs[sid as usize].fields[i as usize];
                        name.push('.');
                        name.push_str(n);
                        t = ft.clone();
                    }
                }
                let line = format!("{name} = {}", self.expr(value));
                self.line(&line);
            }
            StmtKind::JsStore { slice, index, value } => {
                let line = format!("js_store({}, {}, {})", self.expr(slice), self.expr(index), self.expr(value));
                self.line(&line);
            }
            StmtKind::If { cond, then_, else_ } => {
                let line = format!("if {} {{", self.expr(cond));
                self.line(&line);
                self.indent += 1;
                self.block(then_);
                self.indent -= 1;
                if else_.is_empty() {
                    self.line("}");
                } else {
                    self.line("} else {");
                    self.indent += 1;
                    self.block(else_);
                    self.indent -= 1;
                    self.line("}");
                }
            }
            StmtKind::While { cond, body, step, inv, dec } => {
                if inv.is_empty() && dec.is_empty() {
                    let line = format!("while {} {{", self.expr(cond));
                    self.line(&line);
                } else {
                    let line = format!("while {}", self.expr(cond));
                    self.line(&line);
                    self.indent += 2;
                    for i in inv {
                        let line = format!("invariant {}", self.expr(i));
                        self.line(&line);
                    }
                    if !dec.is_empty() {
                        let line = format!("decreases {}", dec.iter().map(|d| self.expr(d)).collect::<Vec<_>>().join(", "));
                        self.line(&line);
                    }
                    self.indent -= 2;
                    self.line("{");
                }
                self.indent += 1;
                self.block(body);
                self.indent -= 1;
                if step.is_empty() {
                    self.line("}");
                } else {
                    self.line("} step {");
                    self.indent += 1;
                    self.block(step);
                    self.indent -= 1;
                    self.line("}");
                }
            }
            StmtKind::Break => self.line("break"),
            StmtKind::Continue => self.line("continue"),
            StmtKind::Return(None) => self.line("return"),
            StmtKind::Return(Some(e)) => {
                let line = format!("return {}", self.expr(e));
                self.line(&line);
            }
            StmtKind::Expr(e) => {
                let line = self.expr(e);
                self.line(&line);
            }
        }
    }

    fn expr(&self, e: &Expr) -> String {
        match &e.kind {
            ExprKind::Lit(Lit::Unit) => "()".into(),
            ExprKind::Lit(Lit::Bool(b)) => b.to_string(),
            ExprKind::Lit(Lit::Int(v)) => format!("{v}{}", e.ty),
            ExprKind::Lit(Lit::F64(v)) => {
                if v.is_nan() {
                    "NaN".into()
                } else if v.is_infinite() {
                    if *v > 0.0 { "inf".into() } else { "-inf".into() }
                } else if *v == 0.0 && v.is_sign_negative() {
                    "-0.0".into()
                } else {
                    format!("{v:?}")
                }
            }
            ExprKind::Var(v) => self.var(*v),
            ExprKind::Unary(op, a) => {
                let o = match op {
                    UnOp::Neg => "-",
                    UnOp::Not => "!",
                    UnOp::BitNot => "~",
                };
                format!("{o}{}", self.atom(a))
            }
            ExprKind::Binary(op, a, b) => format!("{} {} {}", self.atom(a), op.symbol(), self.atom(b)),
            ExprKind::Cond(c, a, b) => format!("if {} {{ {} }} else {{ {} }}", self.expr(c), self.expr(a), self.expr(b)),
            ExprKind::Call(fid, args) => {
                let name = self.m.functions.get(*fid as usize).map(|f| f.name.as_str()).unwrap_or("?");
                format!("{name}({})", self.args(args))
            }
            ExprKind::Len(a) => format!("{}.len", self.atom(a)),
            ExprKind::Index(a, i) => format!("{}[{}]", self.atom(a), self.expr(i)),
            ExprKind::Get(a, i) => format!("{}.get({})", self.atom(a), self.expr(i)),
            ExprKind::Cast(a) => format!("{} as {}", self.atom(a), self.ty(&e.ty)),
            ExprKind::Some(a) => format!("Some({})", self.expr(a)),
            ExprKind::None => "None".into(),
            ExprKind::Intrinsic(i, args) => format!("{}({})", i.name(), self.args(args)),
            ExprKind::StructLit(sid, fields) => {
                let sd = &self.m.structs[*sid as usize];
                let fs: Vec<String> =
                    sd.fields.iter().zip(fields).map(|((n, _), v)| format!("{n}: {}", self.expr(v))).collect();
                format!("{} {{ {} }}", sd.name, fs.join(", "))
            }
            ExprKind::Field(a, idx) => {
                let name = match &a.ty {
                    Ty::Struct(sid) => self.m.structs[*sid as usize].fields[*idx as usize].0.clone(),
                    _ => idx.to_string(),
                };
                format!("{}.{name}", self.atom(a))
            }
            ExprKind::Let(v, init, body) => format!("{{ let {} = {}; {} }}", self.var(*v), self.expr(init), self.expr(body)),
            ExprKind::Result => "result".into(),
            ExprKind::Old(v) => format!("old({})", self.var(*v)),
        }
    }

    fn atom(&self, e: &Expr) -> String {
        let s = self.expr(e);
        match e.kind {
            ExprKind::Binary(..) | ExprKind::Cond(..) | ExprKind::Cast(..) => format!("({s})"),
            _ => s,
        }
    }

    fn args(&self, args: &[Expr]) -> String {
        args.iter().map(|a| self.expr(a)).collect::<Vec<_>>().join(", ")
    }
}
