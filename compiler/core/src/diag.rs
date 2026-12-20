//! Structured diagnostics. Every diagnostic has a stable code, a primary
//! location and optional notes, so an agent can act on it without parsing
//! prose. `render` produces the human form and `to_json` the machine form.

use crate::span::{SourceFile, Span};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Severity {
    Error,
    Warning,
    Note,
}

#[derive(Clone, Debug)]
pub struct Label {
    pub span: Span,
    pub message: String,
}

#[derive(Clone, Debug)]
pub struct Diagnostic {
    pub severity: Severity,
    /// Stable identifier such as `ZT0101`. See `docs/DIAGNOSTICS.md`.
    pub code: &'static str,
    pub message: String,
    pub span: Span,
    pub labels: Vec<Label>,
    pub notes: Vec<String>,
    pub help: Option<String>,
    /// For effect and resource violations: the call path from the
    /// constrained function to the offending operation.
    pub path: Vec<String>,
}

impl Diagnostic {
    pub fn error(code: &'static str, span: Span, message: impl Into<String>) -> Diagnostic {
        Diagnostic {
            severity: Severity::Error,
            code,
            message: message.into(),
            span,
            labels: vec![],
            notes: vec![],
            help: None,
            path: vec![],
        }
    }
    pub fn warning(code: &'static str, span: Span, message: impl Into<String>) -> Diagnostic {
        Diagnostic { severity: Severity::Warning, ..Diagnostic::error(code, span, message) }
    }
    pub fn with_note(mut self, note: impl Into<String>) -> Self {
        self.notes.push(note.into());
        self
    }
    pub fn with_help(mut self, help: impl Into<String>) -> Self {
        self.help = Some(help.into());
        self
    }
    pub fn with_label(mut self, span: Span, message: impl Into<String>) -> Self {
        self.labels.push(Label { span, message: message.into() });
        self
    }
    pub fn with_path(mut self, path: Vec<String>) -> Self {
        self.path = path;
        self
    }
    pub fn is_error(&self) -> bool {
        self.severity == Severity::Error
    }

    pub fn render(&self, file: &SourceFile) -> String {
        let mut out = String::new();
        let sev = match self.severity {
            Severity::Error => "error",
            Severity::Warning => "warning",
            Severity::Note => "note",
        };
        out.push_str(&format!("{sev}[{}]: {}\n", self.code, self.message));
        let (line, col) = file.line_col(self.span.lo);
        out.push_str(&format!("  --> {}:{}:{}\n", file.name, line, col));
        if self.span != Span::DUMMY || line > 0 {
            let text = file.line_text(line);
            let width = format!("{line}").len();
            out.push_str(&format!("{:width$} |\n", ""));
            out.push_str(&format!("{line} | {text}\n"));
            let (end_line, end_col) = file.line_col(self.span.hi.max(self.span.lo + 1) - 1);
            let carets = if end_line == line { (end_col + 1).saturating_sub(col).max(1) } else { 1 };
            out.push_str(&format!(
                "{:width$} | {}{}\n",
                "",
                " ".repeat(col as usize - 1),
                "^".repeat(carets as usize)
            ));
        }
        for l in &self.labels {
            let (ll, lc) = file.line_col(l.span.lo);
            out.push_str(&format!("  = at {}:{}:{}: {}\n", file.name, ll, lc, l.message));
        }
        if !self.path.is_empty() {
            out.push_str("  = path:\n");
            for (i, p) in self.path.iter().enumerate() {
                out.push_str(&format!("      {}{}\n", if i == 0 { "" } else { "-> " }, p));
            }
        }
        for n in &self.notes {
            out.push_str(&format!("  = note: {n}\n"));
        }
        if let Some(h) = &self.help {
            out.push_str(&format!("  = help: {h}\n"));
        }
        out
    }

    pub fn to_json(&self, file: &SourceFile) -> String {
        let (line, col) = file.line_col(self.span.lo);
        let (end_line, end_col) = file.line_col(self.span.hi);
        let sev = match self.severity {
            Severity::Error => "error",
            Severity::Warning => "warning",
            Severity::Note => "note",
        };
        let labels: Vec<String> = self
            .labels
            .iter()
            .map(|l| {
                let (ll, lc) = file.line_col(l.span.lo);
                format!("{{\"line\":{ll},\"column\":{lc},\"message\":{}}}", json_str(&l.message))
            })
            .collect();
        format!(
            "{{\"severity\":\"{sev}\",\"code\":\"{}\",\"message\":{},\"file\":{},\"line\":{line},\"column\":{col},\"endLine\":{end_line},\"endColumn\":{end_col},\"snippet\":{},\"labels\":[{}],\"path\":[{}],\"notes\":[{}],\"help\":{}}}",
            self.code,
            json_str(&self.message),
            json_str(&file.name),
            json_str(file.snippet(self.span)),
            labels.join(","),
            self.path.iter().map(|p| json_str(p)).collect::<Vec<_>>().join(","),
            self.notes.iter().map(|n| json_str(n)).collect::<Vec<_>>().join(","),
            self.help.as_deref().map(json_str).unwrap_or_else(|| "null".into()),
        )
    }
}

pub fn json_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}
