//! Capability policy for filesystem effects (docs/ABI.md §3, §5).
//!
//! Every path coming from a module is relative to the sandbox root and must
//! match one of `manifest.allow_paths`. Absolute paths, `..` components and
//! NUL bytes are denied. Symlinks are resolved and must stay inside the root.

use std::fs::{self, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Component, Path, PathBuf};

use stepcore_abi::io_err;

#[derive(Debug, Clone)]
pub struct Policy {
    root: PathBuf,
    allow_paths: Vec<String>,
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

fn normalize_rel(path: &str) -> Result<Vec<String>, PolicyError> {
    if path.is_empty() {
        return Err(PolicyError::Denied("empty path".into()));
    }
    if path.contains('\0') {
        return Err(PolicyError::Denied("path contains NUL".into()));
    }
    let p = Path::new(path);
    let mut out = Vec::new();
    for c in p.components() {
        match c {
            Component::Normal(s) => {
                let s = s
                    .to_str()
                    .ok_or_else(|| PolicyError::Denied("non-utf8 path".into()))?;
                out.push(s.to_string());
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
    if out.is_empty() {
        // "." — the sandbox root itself (allowed for stat/listing only).
        return Ok(out);
    }
    Ok(out)
}

impl Policy {
    pub fn new(root: impl Into<PathBuf>, allow_paths: Vec<String>) -> Policy {
        Policy {
            root: root.into(),
            allow_paths,
        }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn allowed_prefix(&self, parts: &[String]) -> bool {
        for a in &self.allow_paths {
            let a = a.trim_start_matches("./");
            if a.is_empty() || a == "." {
                return true;
            }
            let ap: Vec<&str> = a
                .split('/')
                .filter(|s| !s.is_empty() && *s != ".")
                .collect();
            if ap.len() <= parts.len() && ap.iter().zip(parts.iter()).all(|(x, y)| x == y) {
                return true;
            }
        }
        false
    }

    /// Check and resolve `path` into a host path inside the sandbox.
    pub fn resolve(&self, path: &str) -> Result<PathBuf, PolicyError> {
        let parts = normalize_rel(path)?;
        if !self.allowed_prefix(&parts) {
            return Err(PolicyError::Denied(format!(
                "path '{path}' is outside allow_paths"
            )));
        }
        let mut full = self.root.clone();
        for p in &parts {
            full.push(p);
        }
        Ok(full)
    }

    fn check_inside_root(&self, resolved: &Path) -> Result<(), PolicyError> {
        let root = fs::canonicalize(&self.root)
            .map_err(|e| PolicyError::Denied(format!("sandbox root unavailable: {e}")))?;
        let parent = resolved.parent().unwrap_or(resolved);
        let canon = if resolved.exists() {
            fs::canonicalize(resolved)
                .map_err(|e| PolicyError::Denied(format!("cannot resolve path: {e}")))?
        } else {
            let cp = fs::canonicalize(parent)
                .map_err(|e| PolicyError::Denied(format!("cannot resolve parent: {e}")))?;
            cp.join(resolved.file_name().unwrap_or_default())
        };
        if !canon.starts_with(&root) {
            return Err(PolicyError::Denied(
                "path escapes sandbox via symlink".into(),
            ));
        }
        Ok(())
    }

    /// EFF_FS_READ. Returns the bytes actually read (0 = EOF), or an ABI io_err code.
    pub fn read(&self, path: &str, offset: u64, len: u32) -> Result<Vec<u8>, u32> {
        let full = self.resolve(path).map_err(|_| io_err::DENIED)?;
        self.check_inside_root(&full).map_err(|_| io_err::DENIED)?;
        let mut f = match fs::File::open(&full) {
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
        let full = self.resolve(path).map_err(|_| io_err::DENIED)?;
        if let Some(parent) = full.parent() {
            if !parent.exists() {
                fs::create_dir_all(parent).map_err(map_io)?;
            }
        }
        self.check_inside_root(&full).map_err(|_| io_err::DENIED)?;
        let mut f = OpenOptions::new()
            .create(true)
            .write(true)
            .read(false)
            .truncate(false)
            .open(&full)
            .map_err(map_io)?;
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
        let full = self.resolve(path).map_err(|_| io_err::DENIED)?;
        if let Some(parent) = full.parent() {
            if !parent.exists() {
                fs::create_dir_all(parent).map_err(map_io)?;
            }
        }
        self.check_inside_root(&full).map_err(|_| io_err::DENIED)?;
        let f = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(false)
            .open(&full)
            .map_err(map_io)?;
        f.set_len(size).map_err(map_io)?;
        Ok(())
    }

    /// EFF_FS_STAT. Returns (size, kind) where kind 1=file, 2=dir.
    pub fn stat(&self, path: &str) -> Result<(u64, u8), u32> {
        let full = self.resolve(path).map_err(|_| io_err::DENIED)?;
        self.check_inside_root(&full).map_err(|_| io_err::DENIED)?;
        let md = fs::metadata(&full).map_err(map_io)?;
        let kind = if md.is_dir() { 2 } else { 1 };
        Ok((if md.is_dir() { 0 } else { md.len() }, kind))
    }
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
