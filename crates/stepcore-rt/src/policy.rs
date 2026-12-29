//! Capability policy for filesystem effects (docs/ABI.md §3, §5).
//!
//! Every path coming from a module is relative to the sandbox root and must
//! match one of `manifest.allow_paths`. Absolute paths, `..` components and
//! NUL bytes are denied. Symlinks are resolved and must stay inside the root.

use std::cell::RefCell;
use std::fs::{self, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Component, Path, PathBuf};

use stepcore_abi::io_err;

#[derive(Debug, Clone)]
pub struct Policy {
    root: PathBuf,
    /// allow_paths entries normalised to `a/b` form once at construction.
    allow_norm: Vec<String>,
    /// Reusable path buffers: resolving a capability path with no symlink
    /// along it performs no heap allocation after warm-up.
    scratch: RefCell<ResolveScratch>,
}

#[derive(Debug, Default, Clone)]
struct ResolveScratch {
    /// Normalised relative path (`a/b`, empty for the sandbox root).
    rel: String,
    /// root joined with `rel`.
    full: PathBuf,
    /// Probe buffer walked component by component for symlinks.
    probe: PathBuf,
    /// Canonical sandbox root, computed once.
    canon_root: Option<PathBuf>,
}

/// Normalise a sandbox-relative path into `rel` (`a/b` form): reject empty,
/// NUL, absolute and `..` paths; drop `.` components.
fn normalize_into(path: &str, rel: &mut String) -> Result<(), PolicyError> {
    rel.clear();
    if path.is_empty() {
        return Err(PolicyError::Denied("empty path".into()));
    }
    if path.contains('\0') {
        return Err(PolicyError::Denied("path contains NUL".into()));
    }
    let mut any = false;
    for c in Path::new(path).components() {
        match c {
            Component::Normal(s) => {
                let s = s
                    .to_str()
                    .ok_or_else(|| PolicyError::Denied("non-utf8 path".into()))?;
                if any {
                    rel.push('/');
                }
                rel.push_str(s);
                any = true;
            }
            Component::CurDir => {}
            Component::ParentDir => {
                return Err(PolicyError::Denied("'..' is not allowed".into()));
            }
            Component::RootDir | Component::Prefix(_) => {
                return Err(PolicyError::Denied("absolute paths are not allowed".into()));
            }
        }
    }
    Ok(())
}

/// Normalise an allow_paths entry: trim leading `./`, split on `/`, drop empty
/// and `.` segments. `""` means "the whole sandbox".
fn normalize_allow(a: &str) -> String {
    let a = a.trim_start_matches("./");
    let mut out = String::new();
    for seg in a.split('/') {
        if seg.is_empty() || seg == "." {
            continue;
        }
        if !out.is_empty() {
            out.push('/');
        }
        out.push_str(seg);
    }
    out
}

#[derive(Debug)]
pub enum PolicyError {
    Denied(String),
}

impl std::fmt::Display for PolicyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PolicyError::Denied(m) => write!(f, "denied: {}", m),
        }
    }
}

impl Policy {
    pub fn new(root: impl Into<PathBuf>, allow_paths: Vec<String>) -> Policy {
        let allow_norm = allow_paths.iter().map(|a| normalize_allow(a)).collect();
        Policy {
            root: root.into(),
            allow_norm,
            scratch: RefCell::new(ResolveScratch::default()),
        }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// `rel` (normalised `a/b`) inside one of the normalised allow_paths?
    fn allowed_rel(&self, rel: &str) -> bool {
        let rb = rel.as_bytes();
        for a in &self.allow_norm {
            if a.is_empty() {
                return true;
            }
            let ab = a.as_bytes();
            if rb.len() >= ab.len() && &rb[..ab.len()] == ab {
                if rb.len() == ab.len() || rb[ab.len()] == b'/' {
                    return true;
                }
            }
        }
        false
    }

    /// Resolve `path` into the scratch buffers and verify containment.
    /// `sc.rel` = normalised relative path, `sc.full` = root-joined host path.
    /// Allocation-free while the scratch buffers fit, except when a symlink is
    /// present along the path (then the canonicalising slow path runs).
    fn prepare(&self, sc: &mut ResolveScratch, path: &str) -> Result<(), PolicyError> {
        normalize_into(path, &mut sc.rel)?;
        if !self.allowed_rel(&sc.rel) {
            return Err(PolicyError::Denied(format!(
                "path '{path}' is outside allow_paths"
            )));
        }
        sc.full.clear();
        sc.full.push(&self.root);
        if !sc.rel.is_empty() {
            for comp in sc.rel.split('/') {
                sc.full.push(comp);
            }
        }
        if sc.canon_root.is_none() {
            let c = fs::canonicalize(&self.root)
                .map_err(|e| PolicyError::Denied(format!("sandbox root unavailable: {e}")))?;
            sc.canon_root = Some(c);
        }
        if sc.rel.is_empty() {
            return Ok(());
        }
        // Fast containment proof: walk the existing prefixes; if none of them
        // is a symlink, the canonical child is the canonical root + rel.
        let mut has_symlink = false;
        sc.probe.clear();
        sc.probe.push(&self.root);
        for comp in sc.rel.split('/') {
            sc.probe.push(comp);
            match fs::symlink_metadata(&sc.probe) {
                Ok(md) => {
                    if md.file_type().is_symlink() {
                        has_symlink = true;
                        break;
                    }
                }
                // The prefix does not exist: nothing deeper can exist either,
                // so no symlink can be traversed.
                Err(_) => break,
            }
        }
        if !has_symlink {
            return Ok(());
        }
        // Slow path (symlink present): canonicalise and re-check against root.
        let root_c = sc.canon_root.as_ref().unwrap();
        let resolved = &sc.full;
        let parent = resolved.parent().unwrap_or(resolved);
        let canon = if resolved.exists() {
            fs::canonicalize(resolved)
                .map_err(|e| PolicyError::Denied(format!("cannot resolve path: {e}")))?
        } else {
            let cp = fs::canonicalize(parent)
                .map_err(|e| PolicyError::Denied(format!("cannot resolve parent: {e}")))?;
            cp.join(resolved.file_name().unwrap_or_default())
        };
        if !canon.starts_with(root_c) {
            return Err(PolicyError::Denied(
                "path escapes sandbox via symlink".into(),
            ));
        }
        Ok(())
    }

    /// Check and resolve `path` into a host path inside the sandbox.
    pub fn resolve(&self, path: &str) -> Result<PathBuf, PolicyError> {
        let mut sc = self.scratch.borrow_mut();
        self.prepare(&mut sc, path)?;
        Ok(sc.full.clone())
    }

    /// EFF_FS_READ. Returns the bytes actually read (0 = EOF), or an ABI io_err code.
    pub fn read(&self, path: &str, offset: u64, len: u32) -> Result<Vec<u8>, u32> {
        let mut sc = self.scratch.borrow_mut();
        self.prepare(&mut sc, path).map_err(|_| io_err::DENIED)?;
        let mut f = match fs::File::open(&sc.full) {
            Ok(f) => f,
            Err(e) => return Err(map_io(e)),
        };
        if offset > 0 {
            f.seek(SeekFrom::Start(offset)).map_err(map_io)?;
        }
        let mut buf = vec![0u8; len as usize];
        let mut got = 0usize;
        while got < buf.len() {
            match f.read(&mut buf[got..]) {
                Ok(0) => break,
                Ok(n) => got += n,
                Err(e) => return Err(map_io(e)),
            }
        }
        buf.truncate(got);
        Ok(buf)
    }

    /// EFF_FS_WRITE. Creates/extends the file; `offset == u64::MAX` means append.
    pub fn write(&self, path: &str, offset: u64, data: &[u8]) -> Result<u32, u32> {
        let mut sc = self.scratch.borrow_mut();
        self.prepare(&mut sc, path).map_err(|_| io_err::DENIED)?;
        // Try the open first; only create missing parent directories on ENOENT
        // (keeps the common case free of an extra metadata probe).
        let mut f = match open_rw(&sc.full) {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                if let Some(parent) = sc.full.parent() {
                    let p = parent.to_path_buf();
                    fs::create_dir_all(&p).map_err(map_io)?;
                }
                open_rw(&sc.full).map_err(map_io)?
            }
            Err(e) => return Err(map_io(e)),
        };
        if offset == u64::MAX {
            f.seek(SeekFrom::End(0)).map_err(map_io)?;
        } else {
            f.seek(SeekFrom::Start(offset)).map_err(map_io)?;
        }
        let mut done = 0usize;
        while done < data.len() {
            match f.write(&data[done..]) {
                Ok(0) => return Err(io_err::IO),
                Ok(n) => done += n,
                Err(e) => return Err(map_io(e)),
            }
        }
        let _ = f.flush();
        Ok(done as u32)
    }

    /// EFF_FS_TRUNCATE. Creates the file if absent and sets its length.
    pub fn truncate(&self, path: &str, size: u64) -> Result<(), u32> {
        let mut sc = self.scratch.borrow_mut();
        self.prepare(&mut sc, path).map_err(|_| io_err::DENIED)?;
        let f = match open_rw(&sc.full) {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                if let Some(parent) = sc.full.parent() {
                    let p = parent.to_path_buf();
                    fs::create_dir_all(&p).map_err(map_io)?;
                }
                open_rw(&sc.full).map_err(map_io)?
            }
            Err(e) => return Err(map_io(e)),
        };
        f.set_len(size).map_err(map_io)?;
        Ok(())
    }

    /// EFF_FS_STAT. Returns (size, kind) where kind 1=file, 2=dir.
    pub fn stat(&self, path: &str) -> Result<(u64, u8), u32> {
        let mut sc = self.scratch.borrow_mut();
        self.prepare(&mut sc, path).map_err(|_| io_err::DENIED)?;
        let md = fs::metadata(&sc.full).map_err(map_io)?;
        let kind = if md.is_dir() { 2 } else { 1 };
        Ok((if md.is_dir() { 0 } else { md.len() }, kind))
    }
}

/// Open (create if absent, no truncate) for writing at an arbitrary offset.
fn open_rw(full: &Path) -> std::io::Result<fs::File> {
    OpenOptions::new()
        .create(true)
        .write(true)
        .read(false)
        .truncate(false)
        .open(full)
}

fn map_io(e: std::io::Error) -> u32 {
    match e.kind() {
        std::io::ErrorKind::NotFound => io_err::NOT_FOUND,
        std::io::ErrorKind::PermissionDenied => io_err::DENIED,
        _ => io_err::IO,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp_root(tag: &str) -> PathBuf {
        let mut p = std::env::temp_dir();
        p.push(format!("stepcore-policy-{}-{}", tag, std::process::id()));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(&p).unwrap();
        p
    }

    #[test]
    fn rejects_escape_attempts() {
        let root = tmp_root("esc");
        let pol = Policy::new(&root, vec![".".into()]);
        assert!(pol.resolve("/etc/passwd").is_err());
        assert!(pol.resolve("../x").is_err());
        assert!(pol.resolve("a/../../x").is_err());
        assert!(pol.resolve("ok/file.txt").is_ok());
        assert!(pol.resolve("").is_err());
        assert!(pol.resolve("a\0b").is_err());
    }

    #[test]
    fn prefix_allowlist() {
        let root = tmp_root("prefix");
        let pol = Policy::new(&root, vec!["data".into()]);
        assert!(pol.resolve("data/a.txt").is_ok());
        assert!(pol.resolve("data").is_ok());
        assert!(pol.resolve("datax/a.txt").is_err());
        assert!(pol.resolve("other.txt").is_err());
    }

    #[test]
    fn write_read_stat_roundtrip() {
        let root = tmp_root("rw");
        let pol = Policy::new(&root, vec![".".into()]);
        assert_eq!(pol.write("sub/f.txt", 0, b"hello ").unwrap(), 6);
        assert_eq!(pol.write("sub/f.txt", 6, b"step").unwrap(), 4);
        assert_eq!(pol.read("sub/f.txt", 0, 64).unwrap(), b"hello step");
        assert_eq!(pol.read("sub/f.txt", 6, 64).unwrap(), b"step");
        assert_eq!(pol.stat("sub/f.txt").unwrap(), (10, 1));
        // append mode
        assert_eq!(pol.write("sub/f.txt", u64::MAX, b"!").unwrap(), 1);
        assert_eq!(pol.read("sub/f.txt", 0, 64).unwrap(), b"hello step!");
        // missing file
        assert_eq!(pol.read("nope.txt", 0, 1), Err(io_err::NOT_FOUND));
        assert_eq!(pol.stat("nope.txt"), Err(io_err::NOT_FOUND));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn write_outside_allowlist_denied() {
        let root = tmp_root("deny");
        let pol = Policy::new(&root, vec!["data".into()]);
        assert_eq!(pol.write("evil.txt", 0, b"x"), Err(io_err::DENIED));
        assert_eq!(pol.read("evil.txt", 0, 1), Err(io_err::DENIED));
        assert_eq!(pol.stat("evil.txt"), Err(io_err::DENIED));
    }

    #[cfg(unix)]
    #[test]
    fn symlink_escape_denied() {
        use std::os::unix::fs::symlink;
        let root = tmp_root("symlink");
        let outside = tmp_root("outside");
        fs::write(outside.join("secret.txt"), b"secret").unwrap();
        symlink(outside.join("secret.txt"), root.join("link.txt")).unwrap();
        let pol = Policy::new(&root, vec![".".into()]);
        assert_eq!(pol.read("link.txt", 0, 100), Err(io_err::DENIED));
        let _ = fs::remove_dir_all(&root);
        let _ = fs::remove_dir_all(&outside);
    }
}
