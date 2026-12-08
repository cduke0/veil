//! Small file helpers: atomic writes, bounded reads, copies.

use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use crate::InjectError;

pub(crate) fn io_err(path: &Path, source: io::Error) -> InjectError {
    InjectError::Io {
        path: path.to_path_buf(),
        source,
    }
}

/// Reads a file, refusing anything larger than `max` bytes.
pub(crate) fn read_limited(path: &Path, max: u64) -> io::Result<Vec<u8>> {
    let f = fs::File::open(path)?;
    let mut buf = Vec::new();
    f.take(max + 1).read_to_end(&mut buf)?;
    if buf.len() as u64 > max {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "file is unexpectedly large",
        ));
    }
    Ok(buf)
}

fn temp_sibling(path: &Path, tag: &str) -> PathBuf {
    static COUNTER: AtomicU32 = AtomicU32::new(0);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    path.with_file_name(format!(".{name}.{tag}-{}-{n}", std::process::id()))
}

/// Writes `data` to `path` atomically: a temp file in the same folder, flushed
/// to disk, then renamed over the target. A read-only target stays read-only.
pub fn write_atomic(path: &Path, data: &[u8]) -> io::Result<()> {
    if let Some(dir) = path.parent()
        && !dir.as_os_str().is_empty()
    {
        fs::create_dir_all(dir)?;
    }
    let tmp = temp_sibling(path, "veil-tmp");
    let result = (|| {
        let mut f = fs::File::create(&tmp)?;
        f.write_all(data)?;
        f.sync_all()?;
        drop(f);
        let readonly = fs::metadata(path)
            .map(|m| m.permissions().readonly())
            .unwrap_or(false);
        if readonly {
            set_readonly(path, false)?;
        }
        match fs::rename(&tmp, path) {
            Ok(()) => {
                if readonly {
                    set_readonly(path, true)?;
                }
                Ok(())
            }
            Err(e) => {
                if readonly {
                    let _ = set_readonly(path, true);
                }
                Err(e)
            }
        }
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

fn set_readonly(path: &Path, readonly: bool) -> io::Result<()> {
    let mut perms = fs::metadata(path)?.permissions();
    #[allow(clippy::permissions_set_readonly_false)]
    perms.set_readonly(readonly);
    fs::set_permissions(path, perms)
}

/// Serializes `value` as pretty JSON and writes it atomically.
pub fn write_json_atomic<T: serde::Serialize>(path: &Path, value: &T) -> Result<(), InjectError> {
    let mut data = serde_json::to_vec_pretty(value)
        .map_err(|e| InjectError::Other(format!("could not serialize {}: {e}", path.display())))?;
    data.push(b'\n');
    write_atomic(path, &data).map_err(|e| io_err(path, e))
}

/// Copies a file, replacing the destination. If the destination is locked
/// (a running exe), it is renamed aside first; the stale copy is removed later.
pub(crate) fn copy_replace(src: &Path, dst: &Path) -> io::Result<()> {
    if let Some(dir) = dst.parent() {
        fs::create_dir_all(dir)?;
    }
    match fs::copy(src, dst) {
        Ok(_) => Ok(()),
        Err(first) if dst.exists() => {
            let aside = temp_sibling(dst, "veil-old");
            fs::rename(dst, &aside).map_err(|_| first)?;
            fs::copy(src, dst).map(|_| ())
        }
        Err(e) => Err(e),
    }
}

/// Total size in bytes of every file under `dir`.
pub(crate) fn dir_size(dir: &Path) -> u64 {
    let Ok(rd) = fs::read_dir(dir) else {
        return 0;
    };
    rd.flatten()
        .map(|e| match e.file_type() {
            Ok(t) if t.is_dir() => dir_size(&e.path()),
            Ok(_) => e.metadata().map(|m| m.len()).unwrap_or(0),
            Err(_) => 0,
        })
        .sum()
}

/// Removes a file; a missing file is fine.
pub(crate) fn remove_file_if_exists(path: &Path) -> io::Result<bool> {
    match fs::remove_file(path) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

/// Removes a folder tree; a missing folder is fine. Clears read-only flags
/// that would otherwise stop the delete.
pub(crate) fn remove_dir_all_if_exists(path: &Path) -> io::Result<bool> {
    match fs::remove_dir_all(path) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => {
            clear_readonly_tree(path);
            fs::remove_dir_all(path).map(|_| true).map_err(|_| e)
        }
    }
}

fn clear_readonly_tree(path: &Path) {
    if let Ok(rd) = fs::read_dir(path) {
        for e in rd.flatten() {
            let p = e.path();
            if e.file_type().is_ok_and(|t| t.is_dir()) {
                clear_readonly_tree(&p);
            } else {
                let _ = set_readonly(&p, false);
            }
        }
    }
}

/// Case-insensitive, separator-insensitive comparison of two Windows paths.
pub fn same_path(a: &Path, b: &Path) -> bool {
    normalize(a) == normalize(b)
}

/// Is `path` inside `dir` (or equal to it)? Case- and separator-insensitive.
pub fn is_within(path: &Path, dir: &Path) -> bool {
    let p = normalize(path);
    let d = normalize(dir);
    p == d || p.starts_with(&format!("{d}\\"))
}

pub(crate) fn normalize(p: &Path) -> String {
    let s = p.to_string_lossy().replace('/', "\\");
    let s = s.strip_prefix(r"\\?\").unwrap_or(&s);
    s.trim_end_matches('\\').to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn atomic_write_replaces_and_keeps_readonly() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("sub").join("f.txt");
        write_atomic(&p, b"one").unwrap();
        assert_eq!(fs::read(&p).unwrap(), b"one");
        set_readonly(&p, true).unwrap();
        write_atomic(&p, b"two").unwrap();
        assert_eq!(fs::read(&p).unwrap(), b"two");
        assert!(fs::metadata(&p).unwrap().permissions().readonly());
        set_readonly(&p, false).unwrap();
        // No temp files left behind.
        let names: Vec<_> = fs::read_dir(p.parent().unwrap())
            .unwrap()
            .flatten()
            .map(|e| e.file_name())
            .collect();
        assert_eq!(names.len(), 1);
    }

    #[test]
    fn read_limited_refuses_big_files() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("f");
        fs::write(&p, vec![b'x'; 100]).unwrap();
        assert_eq!(read_limited(&p, 100).unwrap().len(), 100);
        assert!(read_limited(&p, 99).is_err());
    }

    #[test]
    fn path_helpers() {
        assert!(same_path(
            Path::new(r"C:\Users\A\x"),
            Path::new("c:/users/a/X/")
        ));
        assert!(is_within(
            Path::new(r"C:\Users\A\Discord\app-1\Discord.exe"),
            Path::new(r"c:\users\a\discord")
        ));
        assert!(!is_within(
            Path::new(r"C:\Users\A\DiscordPTB\Discord.exe"),
            Path::new(r"C:\Users\A\Discord")
        ));
        assert!(is_within(
            Path::new(r"\\?\C:\Users\A\Discord\x"),
            Path::new(r"C:\Users\A\Discord")
        ));
    }
}
