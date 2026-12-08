use std::path::PathBuf;

/// Shown if Veil.exe is built before the frontend (e.g. `cargo check
/// --workspace` on a fresh clone, which is what CI does first).
const PLACEHOLDER: &str = r#"<!doctype html>
<html lang="en">
<head><meta charset="utf-8"><title>Veil</title></head>
<body style="font-family: 'Segoe UI', system-ui, sans-serif; background: #111114; color: #e8e8ee; padding: 48px">
<h1 style="font-weight: 600">Veil UI not built</h1>
<p>Run <code>pnpm --filter @veil/app build</code>, then build Veil again.</p>
</body>
</html>
"#;

fn main() {
    let manifest_dir = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").unwrap_or_default());
    let dist = manifest_dir.join("..").join("dist");
    let index = dist.join("index.html");
    if !index.exists()
        && let Err(e) =
            std::fs::create_dir_all(&dist).and_then(|()| std::fs::write(&index, PLACEHOLDER))
    {
        println!("cargo:warning=couldn't write the placeholder app/dist/index.html: {e}");
    }
    println!("cargo:rerun-if-changed=../dist/index.html");
    tauri_build::build();
}
