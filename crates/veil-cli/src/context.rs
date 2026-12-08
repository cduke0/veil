//! Where commands act: the real machine, or (for tests and trying things out)
//! folders, a registry hive file and no process control.

use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result};
use clap::Args;
use veil_inject::install::{Host, Target};
use veil_inject::registry::Registry;
use veil_inject::{NoProcesses, Processes, SystemProcesses};

#[derive(Debug, Clone, Default, Args)]
#[command(next_help_heading = "Sandboxing (for tests; never needed normally)")]
pub struct Overrides {
    /// Put everything under DIR (Local\, Roaming\, StartMenu\, registry.hive)
    /// and never close or start any process.
    #[arg(long, global = true, value_name = "DIR")]
    pub sandbox: Option<PathBuf>,
    /// Use DIR instead of %LOCALAPPDATA% (Veil's folder and Discord's).
    #[arg(long, global = true, value_name = "DIR")]
    pub local_appdata: Option<PathBuf>,
    /// Use DIR instead of %APPDATA% (Veil's settings).
    #[arg(long, global = true, value_name = "DIR")]
    pub roaming_appdata: Option<PathBuf>,
    /// Look for Discord installs under DIR instead of %LOCALAPPDATA%.
    #[arg(long, global = true, value_name = "DIR")]
    pub discord_base: Option<PathBuf>,
    /// Use DIR as the Start menu Programs folder.
    #[arg(long, global = true, value_name = "DIR")]
    pub start_menu: Option<PathBuf>,
    /// Write registry entries into this private hive file instead of HKCU.
    #[arg(long, global = true, value_name = "FILE")]
    pub registry_hive: Option<PathBuf>,
    /// Never close or start processes (Discord, the engine, the app).
    #[arg(long, global = true)]
    pub no_processes: bool,
}

pub struct Ctx {
    pub target: Target,
    pub registry: Box<dyn Registry>,
    pub processes: Box<dyn Processes>,
}

impl Ctx {
    pub fn host(&self) -> Host<'_> {
        Host {
            registry: self.registry.as_ref(),
            processes: self.processes.as_ref(),
        }
    }
}

pub fn target_for(o: &Overrides) -> Target {
    let mut t = match &o.sandbox {
        Some(dir) => Target::sandbox(dir),
        None => Target::system(),
    };
    if let Some(l) = &o.local_appdata {
        t.local_dir = l.join("Veil");
        t.discord_base = l.clone();
    }
    if let Some(r) = &o.roaming_appdata {
        t.roaming_dir = r.join("Veil");
    }
    if let Some(d) = &o.discord_base {
        t.discord_base = d.clone();
    }
    if let Some(s) = &o.start_menu {
        t.start_menu = Some(s.clone());
    }
    t
}

fn open_registry(hive: Option<&Path>) -> Result<Box<dyn Registry>> {
    #[cfg(windows)]
    {
        use veil_inject::registry::WinRegistry;
        Ok(match hive {
            Some(h) => Box::new(
                WinRegistry::app_hive(h)
                    .with_context(|| format!("could not open registry hive {}", h.display()))?,
            ),
            None => Box::new(WinRegistry::current_user()),
        })
    }
    #[cfg(not(windows))]
    {
        let _ = hive;
        Ok(Box::new(veil_inject::registry::MemoryRegistry::default()))
    }
}

pub fn build(o: &Overrides) -> Result<Ctx> {
    let target = target_for(o);
    let hive = o
        .registry_hive
        .clone()
        .or_else(|| o.sandbox.as_ref().map(|d| d.join("registry.hive")));
    let registry = open_registry(hive.as_deref())?;
    let processes: Box<dyn Processes> = if o.no_processes || o.sandbox.is_some() {
        Box::new(NoProcesses)
    } else {
        Box::new(SystemProcesses)
    };
    Ok(Ctx {
        target,
        registry,
        processes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sandbox_puts_everything_in_one_folder() {
        let o = Overrides {
            sandbox: Some(PathBuf::from(r"C:\sb")),
            ..Default::default()
        };
        let t = target_for(&o);
        assert_eq!(t.local_dir, PathBuf::from(r"C:\sb\Local\Veil"));
        assert_eq!(t.roaming_dir, PathBuf::from(r"C:\sb\Roaming\Veil"));
        assert_eq!(t.discord_base, PathBuf::from(r"C:\sb\Local"));
        assert_eq!(t.start_menu, Some(PathBuf::from(r"C:\sb\StartMenu")));
    }

    #[test]
    fn individual_overrides_win() {
        let o = Overrides {
            local_appdata: Some(PathBuf::from(r"C:\l")),
            discord_base: Some(PathBuf::from(r"C:\d")),
            roaming_appdata: Some(PathBuf::from(r"C:\r")),
            start_menu: Some(PathBuf::from(r"C:\s")),
            ..Default::default()
        };
        let t = target_for(&o);
        assert_eq!(t.local_dir, PathBuf::from(r"C:\l\Veil"));
        assert_eq!(t.discord_base, PathBuf::from(r"C:\d"));
        assert_eq!(t.roaming_dir, PathBuf::from(r"C:\r\Veil"));
        assert_eq!(t.start_menu, Some(PathBuf::from(r"C:\s")));
    }
}
