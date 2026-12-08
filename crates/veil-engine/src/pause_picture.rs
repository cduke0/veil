//! The pause screen's own picture on disk: `pause-image.png` next to
//! config.json (so under `VEIL_HOME` in dev runs and tests).
//!
//! Pictures arrive base64 over IPC and are checked, shrunk and re-encoded by
//! `veil_capture::pause_image` before anything is written, so the file only
//! ever holds pixels (no camera or location metadata) and always decodes
//! within the limits. Writes go to a temp file first and replace the old
//! picture in one step. Nothing here logs the picture or its path.

use std::io;
use std::path::{Path, PathBuf};

use veil_capture::pause_image::{
    self, MAX_HEIGHT, MAX_STORED_BYTES, MAX_WIDTH, PauseImage, PauseImageError,
};

pub const FILE_NAME: &str = "pause-image.png";

/// Where the picture lives, given config.json's path.
pub fn path_for(config: &Path) -> PathBuf {
    config.with_file_name(FILE_NAME)
}

/// The stored picture, `None` without one.
pub fn load(path: &Path) -> Result<Option<PauseImage>, PauseImageError> {
    match std::fs::metadata(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(PauseImageError::Corrupt),
        Ok(m) if m.len() > MAX_STORED_BYTES as u64 => return Err(PauseImageError::TooLarge),
        Ok(_) => {}
    }
    let bytes = std::fs::read(path).map_err(|_| PauseImageError::Corrupt)?;
    pause_image::decode(&bytes, MAX_STORED_BYTES).map(Some)
}

/// Why storing failed: a codec problem or a file one.
#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error(transparent)]
    Image(#[from] PauseImageError),
    #[error("couldn't save the picture ({0:?})")]
    Io(io::ErrorKind),
}

/// Replace the stored picture with `image`.
pub fn store(path: &Path, image: &PauseImage) -> Result<(), StoreError> {
    let png = pause_image::encode_png(image, MAX_WIDTH, MAX_HEIGHT)?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| StoreError::Io(e.kind()))?;
    }
    let tmp = path.with_extension("png.tmp");
    let written = std::fs::write(&tmp, &png).and_then(|()| std::fs::rename(&tmp, path));
    if let Err(e) = written {
        let _ = std::fs::remove_file(&tmp);
        return Err(StoreError::Io(e.kind()));
    }
    Ok(())
}

/// Forget the stored picture (fine if there is none).
pub fn remove(path: &Path) -> io::Result<()> {
    match std::fs::remove_file(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        other => other,
    }
}

const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// Standard base64 with padding.
pub fn base64_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b = [
            chunk[0],
            chunk.get(1).copied().unwrap_or(0),
            chunk.get(2).copied().unwrap_or(0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(ALPHABET[((n >> (18 - 6 * i)) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// Standard base64 (padding optional), or a `data:...;base64,` URL as a
/// browser's file reader makes them. `None` for anything else.
pub fn base64_decode(text: &str) -> Option<Vec<u8>> {
    let text = match text.strip_prefix("data:") {
        Some(rest) => rest.split_once(";base64,")?.1,
        None => text,
    };
    let body = text.trim_end_matches('=');
    let pad = text.len() - body.len();
    if pad > 2 || body.len() % 4 == 1 || (pad > 0 && (body.len() + pad) % 4 != 0) {
        return None;
    }
    let mut out = Vec::with_capacity(body.len() / 4 * 3 + 2);
    let mut acc = 0u32;
    let mut bits = 0u32;
    for c in body.bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        };
        acc = (acc << 6) | u32::from(v);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_round_trips() {
        for len in 0..40usize {
            let data: Vec<u8> = (0..len).map(|i| (i * 89 + 7) as u8).collect();
            let enc = base64_encode(&data);
            assert_eq!(enc.len(), len.div_ceil(3) * 4);
            assert_eq!(base64_decode(&enc).as_deref(), Some(&data[..]));
            // Without padding too.
            assert_eq!(
                base64_decode(enc.trim_end_matches('=')).as_deref(),
                Some(&data[..])
            );
        }
        assert_eq!(base64_encode(b"Veil"), "VmVpbA==");
        assert_eq!(base64_decode("VmVpbA==").unwrap(), b"Veil");
        assert_eq!(
            base64_decode("data:image/png;base64,VmVpbA==").unwrap(),
            b"Veil"
        );
    }

    #[test]
    fn base64_rejects_junk() {
        assert_eq!(base64_decode("Vm-p"), None);
        assert_eq!(base64_decode("VmVp bA=="), None);
        assert_eq!(base64_decode("V"), None);
        assert_eq!(base64_decode("VmVpbA==="), None);
        assert_eq!(base64_decode("VmVp="), None);
        assert_eq!(base64_decode("data:image/png,VmVp"), None);
    }

    #[test]
    fn the_picture_lives_next_to_the_config() {
        let p = path_for(Path::new(r"C:\scratch\config.json"));
        assert_eq!(p, Path::new(r"C:\scratch\pause-image.png"));
    }

    #[test]
    fn missing_picture_is_none_and_removing_it_is_fine() {
        let dir = crate::testutil::TempDir::new();
        let path = path_for(&dir.path().join("config.json"));
        assert_eq!(load(&path), Ok(None));
        assert!(remove(&path).is_ok());
    }

    #[cfg(windows)]
    #[test]
    fn store_load_and_remove() {
        let dir = crate::testutil::TempDir::new();
        let path = path_for(&dir.path().join("config.json"));
        let px: Vec<u8> = (0..40 * 20)
            .flat_map(|i| [(i % 256) as u8, 9, 99, 255])
            .collect();
        let img = PauseImage::from_premultiplied_bgra(40, 20, px).unwrap();
        store(&path, &img).unwrap();
        assert!(!path.with_extension("png.tmp").exists());
        let back = load(&path).unwrap().unwrap();
        assert_eq!((back.width(), back.height()), (40, 20));
        assert_eq!(back.pixels(), img.pixels());
        // A broken file is an error, not a crash.
        std::fs::write(&path, b"\x89PNG\r\n\x1a\nbroken").unwrap();
        assert!(load(&path).is_err());
        remove(&path).unwrap();
        assert!(!path.exists());
    }
}
