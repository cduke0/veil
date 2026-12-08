//! The payload archive embedded in VeilSetup.exe. Shared with build.rs.
//!
//! Format: `VEILPAK1`, `u32` entry count, then per entry: `u16` path length,
//! the relative path (UTF-8, `/`-separated), `u64` size, `u64` packed size,
//! and the zlib-compressed bytes (zlib's Adler-32 catches corruption).

use std::fs;
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};

use flate2::Compression;
use flate2::read::ZlibDecoder;
use flate2::write::ZlibEncoder;

const MAGIC: &[u8; 8] = b"VEILPAK1";
/// Refuse absurd entries (the whole payload is a few tens of MB).
const MAX_ENTRY: u64 = 512 * 1024 * 1024;

fn bad(msg: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, format!("payload: {msg}"))
}

fn walk(root: &Path, dir: &Path, out: &mut Vec<(String, PathBuf)>) -> io::Result<()> {
    let mut entries: Vec<_> = fs::read_dir(dir)?.collect::<Result<_, _>>()?;
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        let path = e.path();
        if e.file_type()?.is_dir() {
            walk(root, &path, out)?;
        } else {
            let rel = path
                .strip_prefix(root)
                .map_err(|_| bad("path outside root"))?
                .components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join("/");
            out.push((rel, path));
        }
    }
    Ok(())
}

/// Packs every file under `dir` (sorted, so builds are reproducible).
#[allow(dead_code)] // used by build.rs and tests
pub fn pack_dir(dir: &Path) -> io::Result<Vec<u8>> {
    let mut files = Vec::new();
    walk(dir, dir, &mut files)?;
    let mut out = Vec::new();
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&(files.len() as u32).to_le_bytes());
    for (rel, path) in files {
        let data = fs::read(&path)?;
        let mut enc = ZlibEncoder::new(Vec::new(), Compression::best());
        enc.write_all(&data)?;
        let packed = enc.finish()?;
        let name = rel.as_bytes();
        let name_len = u16::try_from(name.len()).map_err(|_| bad("path too long"))?;
        out.extend_from_slice(&name_len.to_le_bytes());
        out.extend_from_slice(name);
        out.extend_from_slice(&(data.len() as u64).to_le_bytes());
        out.extend_from_slice(&(packed.len() as u64).to_le_bytes());
        out.extend_from_slice(&packed);
    }
    Ok(out)
}

struct Cursor<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    fn take(&mut self, n: usize) -> io::Result<&'a [u8]> {
        let end = self.pos.checked_add(n).ok_or_else(|| bad("overflow"))?;
        let s = self
            .data
            .get(self.pos..end)
            .ok_or_else(|| bad("truncated"))?;
        self.pos = end;
        Ok(s)
    }
    fn u16(&mut self) -> io::Result<u16> {
        Ok(u16::from_le_bytes(
            self.take(2)?.try_into().map_err(|_| bad("u16"))?,
        ))
    }
    fn u32(&mut self) -> io::Result<u32> {
        Ok(u32::from_le_bytes(
            self.take(4)?.try_into().map_err(|_| bad("u32"))?,
        ))
    }
    fn u64(&mut self) -> io::Result<u64> {
        Ok(u64::from_le_bytes(
            self.take(8)?.try_into().map_err(|_| bad("u64"))?,
        ))
    }
}

/// A relative path that can't escape the destination folder.
fn safe_rel(name: &str) -> io::Result<PathBuf> {
    let p = Path::new(name);
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::Normal(part) => out.push(part),
            _ => return Err(bad("unsafe path")),
        }
    }
    if out.as_os_str().is_empty() || name.contains(':') {
        return Err(bad("unsafe path"));
    }
    Ok(out)
}

/// The relative paths stored in a payload, without extracting.
#[allow(dead_code)]
pub fn list(data: &[u8]) -> io::Result<Vec<String>> {
    let mut names = Vec::new();
    each(data, |name, _| {
        names.push(name.to_string());
        Ok(())
    })?;
    Ok(names)
}

fn each(data: &[u8], mut f: impl FnMut(&str, &[u8]) -> io::Result<()>) -> io::Result<()> {
    let mut c = Cursor { data, pos: 0 };
    if c.take(8)? != MAGIC {
        return Err(bad("not a Veil payload"));
    }
    let count = c.u32()?;
    for _ in 0..count {
        let len = c.u16()? as usize;
        let name = std::str::from_utf8(c.take(len)?).map_err(|_| bad("bad name"))?;
        let size = c.u64()?;
        let packed = c.u64()?;
        if size > MAX_ENTRY || packed > MAX_ENTRY {
            return Err(bad("entry too large"));
        }
        let blob = c.take(packed as usize)?;
        f(name, blob)?;
        let _ = size;
    }
    if c.pos != data.len() {
        return Err(bad("trailing data"));
    }
    Ok(())
}

/// Extracts every file into `dest`. Returns the files written.
#[allow(dead_code)]
pub fn unpack(data: &[u8], dest: &Path) -> io::Result<Vec<PathBuf>> {
    let mut written = Vec::new();
    let mut c = Cursor { data, pos: 0 };
    if c.take(8)? != MAGIC {
        return Err(bad("not a Veil payload"));
    }
    let count = c.u32()?;
    for _ in 0..count {
        let len = c.u16()? as usize;
        let name = std::str::from_utf8(c.take(len)?).map_err(|_| bad("bad name"))?;
        let size = c.u64()?;
        let packed = c.u64()?;
        if size > MAX_ENTRY || packed > MAX_ENTRY {
            return Err(bad("entry too large"));
        }
        let blob = c.take(packed as usize)?;
        let rel = safe_rel(name)?;
        let mut bytes = Vec::with_capacity(size as usize);
        ZlibDecoder::new(blob)
            .take(size + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() as u64 != size {
            return Err(bad("size mismatch"));
        }
        let path = dest.join(rel);
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        fs::write(&path, &bytes)?;
        written.push(path);
    }
    if c.pos != data.len() {
        return Err(bad("trailing data"));
    }
    Ok(written)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let src = tempfile::tempdir().unwrap();
        fs::write(src.path().join("veil-engine.exe"), vec![7u8; 100_000]).unwrap();
        fs::create_dir(src.path().join("mod")).unwrap();
        fs::write(src.path().join("mod").join("main.js"), b"// main").unwrap();
        fs::write(src.path().join("mod").join("empty.css"), b"").unwrap();
        let packed = pack_dir(src.path()).unwrap();
        assert!(packed.len() < 2_000, "compressed: {}", packed.len());
        assert_eq!(
            list(&packed).unwrap(),
            vec!["mod/empty.css", "mod/main.js", "veil-engine.exe"]
        );
        let dst = tempfile::tempdir().unwrap();
        let files = unpack(&packed, dst.path()).unwrap();
        assert_eq!(files.len(), 3);
        assert_eq!(
            fs::read(dst.path().join("mod").join("main.js")).unwrap(),
            b"// main"
        );
        assert_eq!(
            fs::read(dst.path().join("veil-engine.exe")).unwrap(),
            vec![7u8; 100_000]
        );
    }

    #[test]
    fn rejects_corruption_and_escapes() {
        let dst = tempfile::tempdir().unwrap();
        assert!(unpack(b"nope", dst.path()).is_err());
        let src = tempfile::tempdir().unwrap();
        fs::write(src.path().join("a.txt"), b"hello hello hello").unwrap();
        let mut packed = pack_dir(src.path()).unwrap();
        let last = packed.len() - 3;
        packed[last] ^= 0xFF;
        assert!(unpack(&packed, dst.path()).is_err());
        let ok = pack_dir(src.path()).unwrap();
        assert!(unpack(&ok[..ok.len() - 1], dst.path()).is_err());

        for evil in ["../x", "/abs", "C:/x", "a/../../b", ""] {
            assert!(safe_rel(evil).is_err(), "{evil}");
        }
        assert_eq!(
            safe_rel("mod/main.js").unwrap(),
            Path::new("mod").join("main.js")
        );
    }
}
