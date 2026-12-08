//! Command line: `VeilSetup.exe [/S] [/uninstall] [/purge] [/nodiscord]
//! [/update] [/relaunch] [/tray] [/source DIR] [/sandbox DIR]`. Switches are
//! case-insensitive and may start with `/` or `-`.

use std::ffi::OsString;
use std::path::PathBuf;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Args {
    /// `/S`: no UI at all.
    pub silent: bool,
    pub uninstall: bool,
    /// `/purge`: with `/uninstall`, also delete settings (silent mode).
    pub purge: bool,
    /// `/nodiscord`: install without the Discord integration.
    pub no_discord: bool,
    /// `/update`: the app's updater. Silent; refuses while Veil is streaming;
    /// keeps the user's Discord choices.
    pub update: bool,
    /// `/relaunch`: open the Veil app again afterwards, whatever happened.
    pub relaunch: bool,
    /// `/tray`: with `/relaunch`, open it in the tray (`--tray`).
    pub tray: bool,
    /// `/source DIR`: install from a folder instead of the embedded payload.
    pub source: Option<PathBuf>,
    /// `/sandbox DIR`: write everything under DIR (testing), no processes.
    pub sandbox: Option<PathBuf>,
    pub help: bool,
}

pub const USAGE: &str = "VeilSetup.exe [/S] [/uninstall] [/purge] [/nodiscord] [/update] \
[/relaunch] [/tray] [/source DIR] [/sandbox DIR]

  (no options)  Install or update Veil, with a window.
  /uninstall    Remove Veil (asks first; offers to remove your settings).
  /S            Silent: no window. Combine with /uninstall to remove silently.
  /purge        With /S /uninstall: also remove your settings.
  /nodiscord    Install without adding Veil to Discord.
  /update       Update an installed Veil, silently. Does nothing while Veil is
                streaming (exit code 4) and keeps your Discord choices.
  /relaunch     With /S or /update: open Veil again afterwards.
  /tray         With /relaunch: open it in the tray.
  /source DIR   Install from a Veil folder instead of the built-in files.
  /sandbox DIR  Testing: put everything under DIR and touch no processes.";

pub fn parse(args: impl IntoIterator<Item = OsString>) -> Result<Args, String> {
    let mut out = Args::default();
    let mut it = args.into_iter();
    while let Some(a) = it.next() {
        let s = a.to_string_lossy().to_string();
        let Some(flag) = s.strip_prefix('/').or_else(|| s.strip_prefix('-')) else {
            return Err(format!("Unexpected argument: {s}"));
        };
        let flag = flag.trim_start_matches('-').to_ascii_lowercase();
        let mut value = |name: &str| {
            it.next()
                .map(PathBuf::from)
                .ok_or_else(|| format!("/{name} needs a folder"))
        };
        match flag.as_str() {
            "s" | "silent" | "quiet" => out.silent = true,
            "uninstall" | "u" => out.uninstall = true,
            "purge" => out.purge = true,
            "nodiscord" | "no-discord" => out.no_discord = true,
            "update" => out.update = true,
            "relaunch" => out.relaunch = true,
            "tray" => out.tray = true,
            "source" => out.source = Some(value("source")?),
            "sandbox" => out.sandbox = Some(value("sandbox")?),
            "?" | "h" | "help" => out.help = true,
            other => return Err(format!("Unknown option: /{other}")),
        }
    }
    if out.update {
        if out.uninstall {
            return Err("/update and /uninstall can't be combined".into());
        }
        // The updater never shows a window.
        out.silent = true;
    }
    if out.relaunch && out.uninstall {
        return Err("/relaunch can't be combined with /uninstall".into());
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(a: &[&str]) -> Result<Args, String> {
        parse(a.iter().map(OsString::from))
    }

    #[test]
    fn modes() {
        assert_eq!(p(&[]).unwrap(), Args::default());
        let a = p(&["/S"]).unwrap();
        assert!(a.silent && !a.uninstall);
        let a = p(&["/s", "/UNINSTALL"]).unwrap();
        assert!(a.silent && a.uninstall);
        let a = p(&["-S", "--uninstall", "/purge"]).unwrap();
        assert!(a.silent && a.uninstall && a.purge);
        let a = p(&["/sandbox", r"C:\t", "/source", r"C:\p", "/nodiscord"]).unwrap();
        assert_eq!(a.sandbox, Some(PathBuf::from(r"C:\t")));
        assert_eq!(a.source, Some(PathBuf::from(r"C:\p")));
        assert!(a.no_discord);
        assert!(p(&["/?"]).unwrap().help);
    }

    #[test]
    fn update_mode_is_silent_and_can_relaunch() {
        let a = p(&["/update"]).unwrap();
        assert!(a.update && a.silent && !a.relaunch && !a.tray);
        let a = p(&["/UPDATE", "/relaunch", "/tray"]).unwrap();
        assert!(a.update && a.silent && a.relaunch && a.tray);
        let a = p(&["/S", "/relaunch"]).unwrap();
        assert!(a.silent && a.relaunch && !a.update);
    }

    #[test]
    fn errors() {
        assert!(p(&["/bogus"]).is_err());
        assert!(p(&["/source"]).is_err());
        assert!(p(&["stray"]).is_err());
        assert!(p(&["/update", "/uninstall"]).is_err());
        assert!(p(&["/S", "/uninstall", "/relaunch"]).is_err());
    }
}
