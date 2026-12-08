//! Build script for VeilSetup.exe:
//! - embeds the app icon (app/src-tauri/icons/icon.ico), the application
//!   manifest (Common Controls v6, PerMonitorV2, asInvoker) and version info;
//! - packs the payload folder named by `VEIL_SETUP_PAYLOAD` (made by
//!   scripts/package.ps1) into `OUT_DIR/payload.bin`, which main.rs embeds.
//!   Without it the file is empty and setup installs from files next to it.

#[path = "src/pack.rs"]
#[allow(dead_code)]
mod pack;

use std::env;
use std::fs;
use std::path::PathBuf;

/// The same multi-size icon Veil.exe uses (drawn by app/src-tauri/icons/source/build_icons.py).
const APP_ICON: &str = "../../app/src-tauri/icons/icon.ico";

const MANIFEST: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <assemblyIdentity type="win32" name="Veil.Setup" version="1.0.0.0" processorArchitecture="*"/>
  <description>Veil Setup</description>
  <dependency>
    <dependentAssembly>
      <assemblyIdentity type="win32" name="Microsoft.Windows.Common-Controls" version="6.0.0.0"
        processorArchitecture="*" publicKeyToken="6595b64144ccf1df" language="*"/>
    </dependentAssembly>
  </dependency>
  <trustInfo xmlns="urn:schemas-microsoft-com:asm.v3">
    <security>
      <requestedPrivileges>
        <requestedExecutionLevel level="asInvoker" uiAccess="false"/>
      </requestedPrivileges>
    </security>
  </trustInfo>
  <compatibility xmlns="urn:schemas-microsoft-com:compatibility.v1">
    <application>
      <supportedOS Id="{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}"/>
    </application>
  </compatibility>
  <application xmlns="urn:schemas-microsoft-com:asm.v3">
    <windowsSettings>
      <dpiAware xmlns="http://schemas.microsoft.com/SMI/2005/WindowsSettings">true/pm</dpiAware>
      <dpiAwareness xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">PerMonitorV2, PerMonitor</dpiAwareness>
      <longPathAware xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">true</longPathAware>
    </windowsSettings>
  </application>
</assembly>
"#;

fn main() {
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR"));
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed={}", APP_ICON);
    println!("cargo:rerun-if-changed=src/pack.rs");
    println!("cargo:rerun-if-env-changed=VEIL_SETUP_PAYLOAD");

    // Payload.
    let payload_out = out.join("payload.bin");
    match env::var_os("VEIL_SETUP_PAYLOAD").map(PathBuf::from) {
        Some(dir) if dir.is_dir() => {
            println!("cargo:rerun-if-changed={}", dir.display());
            let packed = pack::pack_dir(&dir).expect("pack VEIL_SETUP_PAYLOAD");
            fs::write(&payload_out, packed).expect("write payload");
        }
        Some(dir) => panic!("VEIL_SETUP_PAYLOAD={} is not a folder", dir.display()),
        None => fs::write(&payload_out, b"").expect("write empty payload"),
    }

    // Resources (Windows only).
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let manifest_dir =
        PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let ico = manifest_dir.join(APP_ICON);
    let manifest = out.join("VeilSetup.manifest");
    fs::write(&manifest, MANIFEST).expect("write manifest");

    let mut res = winresource::WindowsResource::new();
    res.set_icon(ico.to_str().expect("utf-8 icon path"))
        .set_manifest(MANIFEST)
        .set_language(0x0409);
    if let Err(e) = res.compile() {
        // No resource compiler: still embed the manifest through the linker so
        // Windows never treats "Setup" in the name as a reason to elevate.
        println!(
            "cargo:warning=resource compiler unavailable ({e}); embedding the manifest only, no icon"
        );
        if env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
            println!("cargo:rustc-link-arg=/MANIFEST:EMBED");
            println!("cargo:rustc-link-arg=/MANIFESTINPUT:{}", manifest.display());
        }
    }
}
