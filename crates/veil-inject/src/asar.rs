//! Minimal read-only asar reader: enough to look inside `resources/app.asar`
//! and tell Discord's own archive from a mod's loader shim.
//!
//! Layout: `u32 4`, `u32 header_size`, then a Chromium pickle holding the JSON
//! header (`u32 payload_size`, `u32 json_len`, json, padding). File data starts
//! at `8 + header_size`; file offsets in the JSON are relative to that.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use serde_json::Value;

/// Refuse absurd headers (Discord's own is well under 1 MiB).
const MAX_HEADER: u32 = 64 * 1024 * 1024;
/// We only ever read small text files (index.js, package.json).
pub const MAX_READ: u64 = 1024 * 1024;

pub struct Asar {
    path: PathBuf,
    data_start: u64,
    header: Value,
}

fn bad(msg: &str) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        format!("not an asar archive: {msg}"),
    )
}

impl Asar {
    pub fn open(path: &Path) -> io::Result<Self> {
        let mut f = File::open(path)?;
        let mut head = [0u8; 16];
        f.read_exact(&mut head)?;
        let word = |i: usize| u32::from_le_bytes([head[i], head[i + 1], head[i + 2], head[i + 3]]);
        if word(0) != 4 {
            return Err(bad("bad size pickle"));
        }
        let header_size = word(4);
        let json_len = word(12);
        if header_size > MAX_HEADER || json_len > header_size.saturating_sub(8) {
            return Err(bad("bad header size"));
        }
        let mut json = vec![0u8; json_len as usize];
        f.read_exact(&mut json)?;
        let header: Value = serde_json::from_slice(&json).map_err(|_| bad("bad header json"))?;
        if !header.get("files").is_some_and(Value::is_object) {
            return Err(bad("no files"));
        }
        Ok(Self {
            path: path.to_path_buf(),
            data_start: 8 + u64::from(header_size),
            header,
        })
    }

    fn node(&self, inner: &str) -> Option<&Value> {
        let mut node = &self.header;
        for part in inner.split(['/', '\\']).filter(|p| !p.is_empty()) {
            node = node.get("files")?.get(part)?;
        }
        Some(node)
    }

    /// Names directly inside the archive root.
    pub fn root_entries(&self) -> Vec<String> {
        self.header
            .get("files")
            .and_then(Value::as_object)
            .map(|m| m.keys().cloned().collect())
            .unwrap_or_default()
    }

    pub fn contains(&self, inner: &str) -> bool {
        self.node(inner).is_some()
    }

    /// Reads a (small) file from the archive. Follows `unpacked` files into
    /// `<archive>.unpacked/`. Links are not followed.
    pub fn read(&self, inner: &str) -> io::Result<Vec<u8>> {
        let node = self
            .node(inner)
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no such file in asar"))?;
        let size = node
            .get("size")
            .and_then(Value::as_u64)
            .ok_or_else(|| bad("entry is not a file"))?;
        if size > MAX_READ {
            return Err(bad("file too large"));
        }
        if node.get("unpacked").and_then(Value::as_bool) == Some(true) {
            let mut unpacked = self.path.clone().into_os_string();
            unpacked.push(".unpacked");
            let mut p = PathBuf::from(unpacked);
            for part in inner.split(['/', '\\']).filter(|p| !p.is_empty()) {
                p.push(part);
            }
            return std::fs::read(p);
        }
        let offset: u64 = match node.get("offset") {
            Some(Value::String(s)) => s.parse().map_err(|_| bad("bad offset"))?,
            Some(Value::Number(n)) => n.as_u64().ok_or_else(|| bad("bad offset"))?,
            _ => return Err(bad("missing offset")),
        };
        let mut f = File::open(&self.path)?;
        f.seek(SeekFrom::Start(self.data_start + offset))?;
        let mut buf = vec![0u8; size as usize];
        f.read_exact(&mut buf)?;
        Ok(buf)
    }
}

/// Builds an asar archive in memory. Used by tests and fixtures.
pub fn build(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut root = serde_json::Map::new();
    let mut data = Vec::new();
    for (name, bytes) in files {
        let mut node = &mut root;
        let parts: Vec<&str> = name.split('/').collect();
        for dir in &parts[..parts.len() - 1] {
            let entry = node
                .entry((*dir).to_string())
                .or_insert_with(|| serde_json::json!({ "files": {} }));
            node = entry
                .get_mut("files")
                .and_then(Value::as_object_mut)
                .expect("directory node");
        }
        node.insert(
            parts[parts.len() - 1].to_string(),
            serde_json::json!({ "size": bytes.len(), "offset": data.len().to_string() }),
        );
        data.extend_from_slice(bytes);
    }
    let json = serde_json::to_vec(&serde_json::json!({ "files": root })).expect("json");
    let padded = json.len().div_ceil(4) * 4;
    let header_size = (8 + padded) as u32;
    let mut out = Vec::new();
    out.extend_from_slice(&4u32.to_le_bytes());
    out.extend_from_slice(&header_size.to_le_bytes());
    out.extend_from_slice(&((4 + padded) as u32).to_le_bytes());
    out.extend_from_slice(&(json.len() as u32).to_le_bytes());
    out.extend_from_slice(&json);
    out.resize(out.len() + (padded - json.len()), 0);
    out.extend_from_slice(&data);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Byte-for-byte the layout of a Vencord installer shim (synthetic path).
    fn vencord_shim() -> Vec<u8> {
        let index = br#"require("C:\\Users\\Test\\AppData\\Roaming\\Vencord\\dist\\patcher.js")"#;
        let pkg = b"{\n\t\"name\": \"discord\",\n\t\"main\": \"index.js\"\n}";
        let json = format!(
            r#"{{"files":{{"index.js":{{"size":{},"offset":"0"}},"package.json":{{"size":{},"offset":"{}"}}}}}}"#,
            index.len(),
            pkg.len(),
            index.len()
        );
        let padded = json.len().div_ceil(4) * 4;
        let mut out = Vec::new();
        out.extend_from_slice(&4u32.to_le_bytes());
        out.extend_from_slice(&((8 + padded) as u32).to_le_bytes());
        out.extend_from_slice(&((4 + padded) as u32).to_le_bytes());
        out.extend_from_slice(&(json.len() as u32).to_le_bytes());
        out.extend_from_slice(json.as_bytes());
        out.resize(16 + padded, 0);
        out.extend_from_slice(index);
        out.extend_from_slice(pkg);
        out
    }

    #[test]
    fn reads_shim_layout() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("app.asar");
        std::fs::write(&p, vencord_shim()).unwrap();
        let a = Asar::open(&p).unwrap();
        let mut names = a.root_entries();
        names.sort();
        assert_eq!(names, vec!["index.js", "package.json"]);
        let index = String::from_utf8(a.read("index.js").unwrap()).unwrap();
        assert!(index.contains("Vencord"));
        assert!(
            String::from_utf8(a.read("package.json").unwrap())
                .unwrap()
                .contains("\"main\"")
        );
    }

    #[test]
    fn builder_matches_reader_with_dirs_and_unpacked() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("app.asar");
        std::fs::write(
            &p,
            build(&[("app_bootstrap/index.js", b"boot"), ("package.json", b"{}")]),
        )
        .unwrap();
        let a = Asar::open(&p).unwrap();
        assert!(a.contains("app_bootstrap/index.js"));
        assert_eq!(a.read("app_bootstrap/index.js").unwrap(), b"boot");
        assert_eq!(a.read("package.json").unwrap(), b"{}");
        assert!(a.read("missing.js").is_err());
        assert!(a.read("app_bootstrap").is_err());

        // An unpacked entry is read from app.asar.unpacked/.
        let json = br#"{"files":{"x.js":{"size":3,"unpacked":true}}}"#;
        let mut raw = Vec::new();
        let padded = json.len().div_ceil(4) * 4;
        raw.extend_from_slice(&4u32.to_le_bytes());
        raw.extend_from_slice(&((8 + padded) as u32).to_le_bytes());
        raw.extend_from_slice(&((4 + padded) as u32).to_le_bytes());
        raw.extend_from_slice(&(json.len() as u32).to_le_bytes());
        raw.extend_from_slice(json);
        raw.resize(16 + padded, 0);
        let p2 = dir.path().join("u.asar");
        std::fs::write(&p2, raw).unwrap();
        std::fs::create_dir(dir.path().join("u.asar.unpacked")).unwrap();
        std::fs::write(dir.path().join("u.asar.unpacked").join("x.js"), b"abc").unwrap();
        assert_eq!(Asar::open(&p2).unwrap().read("x.js").unwrap(), b"abc");
    }

    #[test]
    fn rejects_garbage() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("bad.asar");
        std::fs::write(&p, b"module.exports = 1; // not an asar at all").unwrap();
        assert!(Asar::open(&p).is_err());
        std::fs::write(&p, b"\x04\0\0\0").unwrap();
        assert!(Asar::open(&p).is_err());
    }
}
