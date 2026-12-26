//! Comparing and writing the files a build produces, so that no output,
//! evidence, declarations or emitted source can land on the source or on
//! each other, through a different spelling, a hard link or a symlink
//! (journal E33, review).

use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};

/// `p` made absolute, with `.` and `..` resolved, and its parent directory
/// canonicalized when it exists (so `./b/p`, `b/p` and `b/../b/p` agree,
/// and so do two spellings through a symlinked directory). The last
/// component is kept as written: it may not exist yet, and a symlink there
/// is compared by what it points at only through [`same_file`].
pub fn normalize(p: &Path) -> PathBuf {
    let abs = std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf());
    // The parent as the file system resolves it (`link/..` is not `.`),
    // when it exists; otherwise lexically.
    if let (Some(parent), Some(name)) = (abs.parent(), abs.file_name()) {
        if let Ok(c) = std::fs::canonicalize(parent) {
            return c.join(name);
        }
    }
    lexical(&abs)
}

fn lexical(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out
}

/// The device and inode of the file `p` names, following symlinks.
fn id(p: &Path) -> Option<(u64, u64)> {
    std::fs::metadata(p).ok().map(|m| (m.dev(), m.ino()))
}

/// Whether `a` and `b` are, or would be, the same file: the same
/// normalized path, or (once both exist) the same device and inode, which
/// also catches hard links and symlinks.
pub fn same_file(a: &Path, b: &Path) -> bool {
    if normalize(a) == normalize(b) {
        return true;
    }
    matches!((id(a), id(b)), (Some(x), Some(y)) if x == y)
}

/// The first pair in `paths` (labelled) that names the same file, if any.
pub fn first_clash<'a>(paths: &'a [(String, PathBuf)]) -> Option<(&'a (String, PathBuf), &'a (String, PathBuf))> {
    for (i, a) in paths.iter().enumerate() {
        for b in &paths[i + 1..] {
            if same_file(&a.1, &b.1) {
                return Some((a, b));
            }
        }
    }
    None
}

pub fn is_symlink(p: &Path) -> bool {
    std::fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_symlink())
}

/// Write `bytes` to `path` without writing through what is there: to a new
/// file in the same directory, then renamed over `path`. A hard link or a
/// symlink at `path` is replaced as a directory entry; the file it led to
/// is not changed.
pub fn write_replacing(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let dir = match path.parent() {
        Some(d) if !d.as_os_str().is_empty() => d.to_path_buf(),
        _ => PathBuf::from("."),
    };
    let name = path.file_name().map_or_else(|| "out".into(), |n| n.to_string_lossy().into_owned());
    for k in 0..64u32 {
        let tmp = dir.join(format!(".{name}.zoni-{}-{k}.tmp", std::process::id()));
        let mut f = match std::fs::OpenOptions::new().write(true).create_new(true).open(&tmp) {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        };
        let r = f.write_all(bytes).and_then(|_| f.sync_all()).and_then(|_| std::fs::rename(&tmp, path));
        if r.is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
        return r;
    }
    Err(std::io::Error::new(std::io::ErrorKind::AlreadyExists, "no free temporary name"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spellings_links_and_symlinks() {
        let d = std::env::temp_dir().join(format!("zoni-paths-{}", std::process::id()));
        std::fs::create_dir_all(d.join("b")).unwrap();
        assert!(same_file(&d.join("b/p"), &d.join("./b/p")));
        assert!(same_file(&d.join("b/p"), &d.join("b/../b/p")));
        assert!(!same_file(&d.join("b/p"), &d.join("b/q")));
        std::fs::write(d.join("src"), "x").unwrap();
        std::fs::hard_link(d.join("src"), d.join("hard")).unwrap();
        std::os::unix::fs::symlink(d.join("src"), d.join("soft")).unwrap();
        assert!(same_file(&d.join("src"), &d.join("hard")) && same_file(&d.join("soft"), &d.join("src")));
        // Writing through either replaces the entry, never the source.
        write_replacing(&d.join("hard"), b"new").unwrap();
        write_replacing(&d.join("soft"), b"new").unwrap();
        assert_eq!(std::fs::read_to_string(d.join("src")).unwrap(), "x");
        assert!(!is_symlink(&d.join("soft")));
        let _ = std::fs::remove_dir_all(&d);
    }
}
