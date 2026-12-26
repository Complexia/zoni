//! `zoni.toml`, the project file that `zoni build` reads when it is given no
//! FILE (docs/PROJECT.md).
//!
//! One `[[build]]` table per output. Every key is listed in [`Entry`]; any
//! other key, in a table or at the top level, is an error, as is a value of
//! the wrong type. Paths are relative to the directory of `zoni.toml`.
//!
//! Settings that request a guarantee (`strict`, `proved`) are never weakened
//! by the command line without `--allow-weaker`: see [`resolve`].

use std::path::{Path, PathBuf};

use serde::Deserialize;

pub const FILE_NAME: &str = "zoni.toml";

#[derive(Deserialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct Project {
    #[serde(default)]
    pub build: Vec<Entry>,
}

#[derive(Deserialize, Debug, Clone, Copy, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum Target {
    #[default]
    Exe,
    Node,
}

#[derive(Deserialize, Debug, Clone, Copy, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum Backend {
    #[default]
    C,
    Rust,
    Rattle,
}

impl Target {
    pub fn as_str(self) -> &'static str {
        match self {
            Target::Exe => "exe",
            Target::Node => "node",
        }
    }
}

impl Backend {
    pub fn as_str(self) -> &'static str {
        match self {
            Backend::C => "c",
            Backend::Rust => "rust",
            Backend::Rattle => "rattle",
        }
    }
}

/// One `[[build]]` table: one output.
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    /// Selects the build with `zoni build --name`. Defaults to the output's
    /// file name.
    pub name: Option<String>,
    /// The `.ts` or `.zn` file to compile.
    pub source: PathBuf,
    /// The executable or addon to write. For `target = "node"`, the
    /// declarations go next to it with the extension `.d.ts`.
    pub output: PathBuf,
    #[serde(default)]
    pub target: Target,
    #[serde(default)]
    pub backend: Backend,
    /// `--strict`: fail, and leave no output, unless every guarantee the
    /// source states is established.
    #[serde(default)]
    pub strict: bool,
    /// `--proved`: a proved Rattle build (needs `backend = "rattle"`).
    #[serde(default)]
    pub proved: bool,
    /// `--evidence`: where to write the build's evidence.
    pub evidence: Option<PathBuf>,
    /// `false` is `--no-trap-proofs`: keep every run-time check.
    #[serde(default = "yes")]
    pub trap_proofs: bool,
    /// `--cc` and `--opt`.
    pub cc: Option<String>,
    pub opt: Option<String>,
}

fn yes() -> bool {
    true
}

impl Entry {
    pub fn name(&self) -> String {
        self.name.clone().unwrap_or_else(|| self.output.file_name().map_or_else(|| self.output.display().to_string(), |n| n.to_string_lossy().into_owned()))
    }
}

unsafe extern "C" {
    fn geteuid() -> u32;
}

/// The nearest `zoni.toml` in `dir` or one of its parents, as a path that is
/// relative to `dir` when `dir` is `.` (so messages stay short).
///
/// The search stops after the first directory that holds `.git` (the
/// repository's root) or is `$HOME`, so a `zoni.toml` in a shared parent
/// directory is never used: its `cc` would run as the user. A candidate
/// that the current user does not own (or a symlink to one) is an error,
/// not a project.
pub fn find(dir: &Path) -> Result<Option<PathBuf>, String> {
    use std::os::unix::fs::MetadataExt;
    let Ok(abs) = std::path::absolute(dir) else { return Ok(None) };
    let home = std::env::var_os("HOME").map(PathBuf::from).and_then(|h| std::fs::canonicalize(h).ok());
    // SAFETY: geteuid has no preconditions.
    let me = unsafe { geteuid() };
    for (k, anc) in abs.ancestors().enumerate() {
        let candidate = anc.join(FILE_NAME);
        if let Ok(link) = std::fs::symlink_metadata(&candidate) {
            let target = std::fs::metadata(&candidate);
            if target.as_ref().is_ok_and(|m| m.is_file()) {
                if link.uid() != me || target.as_ref().is_ok_and(|m| m.uid() != me) {
                    return Err(format!("error: {} is not owned by the current user; not using it", candidate.display()));
                }
                if dir == Path::new(".") {
                    let mut rel = PathBuf::new();
                    for _ in 0..k {
                        rel.push("..");
                    }
                    return Ok(Some(rel.join(FILE_NAME)));
                }
                return Ok(Some(candidate));
            }
        }
        if anc.join(".git").exists() || home.as_deref().is_some_and(|h| std::fs::canonicalize(anc).is_ok_and(|a| a == h)) {
            break;
        }
    }
    Ok(None)
}

/// Parse and check a project file's text. `dir` is the directory paths are
/// relative to; it is joined onto every relative path.
pub fn parse(text: &str, file: &Path) -> Result<Vec<Entry>, String> {
    let p: Project = toml::from_str(text).map_err(|e| format!("error: {}: {}", file.display(), e.to_string().trim_end()))?;
    if p.build.is_empty() {
        return Err(format!("error: {}: no [[build]] table (each output is one [[build]] with `source` and `output`)", file.display()));
    }
    let dir = file.parent().unwrap_or(Path::new(""));
    let mut names = std::collections::BTreeSet::new();
    let mut out = vec![];
    for mut e in p.build {
        let name = e.name();
        let what = format!("error: {}: build `{name}`", file.display());
        if !names.insert(name.clone()) {
            return Err(format!("{what}: the name is used twice (set `name` to tell builds apart)"));
        }
        if e.target == Target::Node && e.backend != Backend::C {
            return Err(format!("{what}: `target = \"node\"` needs `backend = \"c\"`"));
        }
        if e.proved && e.backend != Backend::Rattle {
            return Err(format!("{what}: `proved = true` needs `backend = \"rattle\"`"));
        }
        for (key, v) in [("cc", &e.cc), ("opt", &e.opt)] {
            if v.as_deref().is_some_and(|s| s.trim().is_empty()) {
                return Err(format!("{what}: `{key}` is empty"));
            }
        }
        for (key, p) in [("source", Some(&e.source)), ("output", Some(&e.output)), ("evidence", e.evidence.as_ref())] {
            if p.is_some_and(|p| p.as_os_str().is_empty()) {
                return Err(format!("{what}: `{key}` is empty"));
            }
        }
        e.source = join(dir, &e.source);
        e.output = join(dir, &e.output);
        e.evidence = e.evidence.map(|p| join(dir, &p));
        e.name = Some(name);
        out.push(e);
    }
    // What each build writes, compared as files (spellings, links): no two
    // the same, and none a source.
    let mut writes: Vec<(String, PathBuf)> = vec![];
    for e in &out {
        let n = e.name();
        writes.push((format!("build `{n}`'s output"), e.output.clone()));
        if let Some(ev) = &e.evidence {
            writes.push((format!("build `{n}`'s evidence"), ev.clone()));
        }
        if e.target == Target::Node {
            writes.push((format!("build `{n}`'s declarations"), e.output.with_extension("d.ts")));
        }
    }
    if let Some((a, b)) = crate::paths::first_clash(&writes) {
        return Err(format!("error: {}: {} ({}) and {} ({}) are the same file", file.display(), a.0, a.1.display(), b.0, b.1.display()));
    }
    for e in &out {
        if let Some(w) = writes.iter().find(|w| crate::paths::same_file(&w.1, &e.source)) {
            return Err(format!("error: {}: {} ({}) is build `{}`'s source", file.display(), w.0, w.1.display(), e.name()));
        }
    }
    Ok(out)
}

fn join(dir: &Path, p: &Path) -> PathBuf {
    if p.is_absolute() || dir.as_os_str().is_empty() || dir == Path::new(".") { p.to_path_buf() } else { dir.join(p) }
}

/// What the command line says, for one build.
#[derive(Default, Clone)]
pub struct Flags {
    pub output: Option<PathBuf>,
    pub target: Option<String>,
    pub backend: Option<String>,
    pub cc: Option<String>,
    pub opt: Option<String>,
    pub strict: bool,
    pub no_strict: bool,
    pub proved: bool,
    pub no_trap_proofs: bool,
    pub evidence: Option<PathBuf>,
    pub allow_weaker: bool,
}

/// The settings one build runs with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resolved {
    pub source: PathBuf,
    pub output: PathBuf,
    pub target: String,
    pub backend: String,
    pub cc: String,
    pub opt: String,
    pub strict: bool,
    pub proved: bool,
    pub trap_proofs: bool,
    pub evidence: Option<PathBuf>,
    /// Guarantees the file requests that `--allow-weaker` let the command
    /// line drop (printed as warnings).
    pub weakened: Vec<String>,
}

/// Command-line flags override the file, except that a flag may not drop a
/// guarantee the file requests (`strict`, `proved`) unless `--allow-weaker`
/// is given too. Flags that only add a guarantee (`--strict`, `--proved`)
/// or keep more checks (`--no-trap-proofs`) are always accepted.
pub fn resolve(e: &Entry, f: &Flags) -> Result<Resolved, String> {
    let name = e.name();
    let backend = f.backend.clone().unwrap_or_else(|| e.backend.as_str().to_string());
    let target = f.target.clone().unwrap_or_else(|| e.target.as_str().to_string());
    let mut weakened = vec![];
    if e.strict && f.no_strict {
        weakened.push(format!("`strict = true` (by --no-strict)"));
    }
    if e.proved && backend != "rattle" {
        weakened.push(format!("`proved = true` (by --backend {backend})"));
    }
    if !weakened.is_empty() && !f.allow_weaker {
        return Err(format!(
            "error: zoni.toml asks build `{name}` for {}, and the command line would drop it; pass --allow-weaker to build it anyway",
            weakened.join(" and ")
        ));
    }
    Ok(Resolved {
        source: e.source.clone(),
        output: f.output.clone().unwrap_or_else(|| e.output.clone()),
        target,
        cc: f.cc.clone().or_else(|| e.cc.clone()).unwrap_or_else(|| "clang".into()),
        opt: f.opt.clone().or_else(|| e.opt.clone()).unwrap_or_else(|| "-O2".into()),
        strict: f.strict || (e.strict && !f.no_strict),
        proved: f.proved || (e.proved && backend == "rattle"),
        trap_proofs: e.trap_proofs && !f.no_trap_proofs,
        evidence: f.evidence.clone().or_else(|| e.evidence.clone()),
        backend,
        weakened,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one(text: &str) -> Result<Entry, String> {
        parse(text, Path::new("proj/zoni.toml")).map(|mut v| v.remove(0))
    }

    #[test]
    fn minimal_entry_and_defaults() {
        let e = one("[[build]]\nsource = \"src/a.ts\"\noutput = \"build/a\"\n").unwrap();
        assert_eq!(e.source, Path::new("proj/src/a.ts"));
        assert_eq!(e.output, Path::new("proj/build/a"));
        assert_eq!((e.target, e.backend, e.strict, e.proved, e.trap_proofs), (Target::Exe, Backend::C, false, false, true));
        assert_eq!(e.name.as_deref(), Some("a"));
        let r = resolve(&e, &Flags::default()).unwrap();
        assert_eq!((r.target.as_str(), r.backend.as_str(), r.cc.as_str(), r.opt.as_str()), ("exe", "c", "clang", "-O2"));
    }

    #[test]
    fn unknown_keys_and_bad_values_are_errors() {
        for (text, want) in [
            ("[[build]]\nsource = \"a.ts\"\noutput = \"a\"\nverified = true\n", "unknown field `verified`"),
            ("[[build]]\nsource = \"a.ts\"\noutput = \"a\"\n[project]\nname = \"x\"\n", "unknown field `project`"),
            ("version = 1\n[[build]]\nsource = \"a.ts\"\noutput = \"a\"\n", "unknown field `version`"),
            ("[[build]]\nsource = \"a.ts\"\noutput = \"a\"\ntarget = \"wasm\"\n", "unknown variant `wasm`"),
            ("[[build]]\nsource = \"a.ts\"\noutput = \"a\"\nstrict = \"yes\"\n", "invalid type"),
            ("[[build]]\nsource = \"a.ts\"\n", "missing field `output`"),
            ("[[build]]\noutput = \"a\"\n", "missing field `source`"),
            ("", "no [[build]] table"),
            ("[[build]]\nsource = \"a.ts\"\noutput = \"a\"\n[[build]]\nsource = \"b.ts\"\noutput = \"a\"\n", "used twice"),
            ("[[build]]\nname = \"x\"\nsource = \"a.ts\"\noutput = \"a\"\n[[build]]\nsource = \"b.ts\"\noutput = \"a\"\n", "are the same file"),
            ("[[build]]\nname = \"x\"\nsource = \"a.ts\"\noutput = \"b/p\"\nstrict = true\n[[build]]\nsource = \"b.ts\"\noutput = \"./b/p\"\n", "are the same file"),
            ("[[build]]\nname = \"x\"\nsource = \"a.ts\"\noutput = \"p\"\n[[build]]\nsource = \"b.ts\"\noutput = \"q\"\nevidence = \"b/../p\"\n", "are the same file"),
            ("[[build]]\nname = \"x\"\nsource = \"a.ts\"\noutput = \"p.node\"\ntarget = \"node\"\n[[build]]\nsource = \"b.ts\"\noutput = \"p.d.ts\"\n", "are the same file"),
            ("[[build]]\nname = \"x\"\nsource = \"a.ts\"\noutput = \"p\"\n[[build]]\nsource = \"b.ts\"\noutput = \"./a.ts\"\n", "is build `x`'s source"),
            ("[[build]]\nsource = \"a.ts\"\noutput = \"a\"\ntarget = \"node\"\nbackend = \"rust\"\n", "needs `backend = \"c\"`"),
            ("[[build]]\nsource = \"a.ts\"\noutput = \"a\"\nproved = true\n", "needs `backend = \"rattle\"`"),
            ("[[build]]\nsource = \"\"\noutput = \"a\"\n", "`source` is empty"),
        ] {
            let err = one(text).unwrap_err();
            assert!(err.contains(want), "{text:?}: {err}");
        }
    }

    #[test]
    fn flags_override_but_never_silently_weaken() {
        let e = one("[[build]]\nsource = \"a.ts\"\noutput = \"a\"\nbackend = \"rattle\"\nstrict = true\nproved = true\nevidence = \"ev.json\"\n").unwrap();
        let r = resolve(&e, &Flags::default()).unwrap();
        assert!(r.strict && r.proved && r.weakened.is_empty());
        assert_eq!(r.evidence.as_deref(), Some(Path::new("proj/ev.json")));
        // Overrides that keep every guarantee.
        let f = Flags { output: Some("elsewhere".into()), evidence: Some("e2.json".into()), opt: Some("-O3".into()), ..Default::default() };
        let r = resolve(&e, &f).unwrap();
        assert_eq!((r.output.as_path(), r.evidence.as_deref(), r.opt.as_str()), (Path::new("elsewhere"), Some(Path::new("e2.json")), "-O3"));
        assert!(r.strict && r.proved);
        // Flags that would drop a requested guarantee fail.
        for f in [Flags { no_strict: true, ..Default::default() }, Flags { backend: Some("c".into()), ..Default::default() }] {
            let err = resolve(&e, &f).unwrap_err();
            assert!(err.contains("--allow-weaker"), "{err}");
            let r = resolve(&e, &Flags { allow_weaker: true, ..f }).unwrap();
            assert_eq!(r.weakened.len(), 1);
        }
        let r = resolve(&e, &Flags { no_strict: true, backend: Some("c".into()), allow_weaker: true, ..Default::default() }).unwrap();
        assert!(!r.strict && !r.proved && r.weakened.len() == 2);
        // Strengthening is always allowed.
        let e = one("[[build]]\nsource = \"a.ts\"\noutput = \"a\"\n").unwrap();
        let r = resolve(&e, &Flags { strict: true, no_trap_proofs: true, ..Default::default() }).unwrap();
        assert!(r.strict && !r.trap_proofs);
        // `trap_proofs = false` in the file is kept whatever the flags say.
        let e = one("[[build]]\nsource = \"a.ts\"\noutput = \"a\"\ntrap_proofs = false\n").unwrap();
        assert!(!resolve(&e, &Flags::default()).unwrap().trap_proofs);
    }

    #[test]
    fn found_in_a_parent_up_to_the_repository() {
        let root = std::env::temp_dir().join(format!("zoni-project-find-{}", std::process::id()));
        let sub = root.join("repo/a/b");
        std::fs::create_dir_all(&sub).unwrap();
        assert_eq!(find(&sub).unwrap().filter(|p| p.starts_with(&root)), None);
        // Above the repository's root: not used.
        std::fs::write(root.join(FILE_NAME), "").unwrap();
        std::fs::create_dir_all(root.join("repo/.git")).unwrap();
        assert_eq!(find(&sub).unwrap(), None);
        std::fs::write(root.join("repo").join(FILE_NAME), "").unwrap();
        assert_eq!(find(&sub).unwrap(), Some(root.join("repo").join(FILE_NAME)));
        std::fs::write(sub.join(FILE_NAME), "").unwrap();
        assert_eq!(find(&sub).unwrap(), Some(sub.join(FILE_NAME)));
        let _ = std::fs::remove_dir_all(&root);
    }
}
