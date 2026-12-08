//! The setup window's flow as plain logic: which page shows, what each button
//! does, when background work starts and finishes. `ui.rs` only renders the
//! pages this produces, so the flow is tested without a window.
//!
//! Install:   Welcome → Working → (AskRestart → Working) → Done | Failed
//! Uninstall: Confirm → Working → (AskRestart → Working) → Done | Failed

use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};

use veil_inject::install::{DiscordAction, InstallReport, Progress, UninstallReport};
use veil_inject::{DiscordInstall, InstallStatus, channel_label};

use crate::flow::{self, SetupEnv};

pub const ID_INSTALL: i32 = 100;
pub const ID_RETRY: i32 = 101;
pub const ID_RESTART: i32 = 200;
pub const ID_LATER: i32 = 201;
pub const ID_OPEN: i32 = 300;
pub const ID_UNINSTALL: i32 = 400;
/// The standard Cancel button's result.
pub const ID_CANCEL: i32 = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Install,
    Uninstall,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    App,
    Error,
    Warning,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Common {
    Cancel,
    Close,
}

/// One page of the dialog, described in plain data.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageSpec {
    pub instruction: String,
    pub content: String,
    pub icon: Icon,
    /// (id, text). With `command_links`, text after `\n` is the note line.
    pub buttons: Vec<(i32, String)>,
    pub command_links: bool,
    pub common: Vec<Common>,
    pub default_button: i32,
    pub verification: Option<(String, bool)>,
    pub expanded: Option<String>,
    pub footer: Option<String>,
    pub progress: bool,
}

impl PageSpec {
    fn new(instruction: impl Into<String>, content: impl Into<String>) -> Self {
        Self {
            instruction: instruction.into(),
            content: content.into(),
            icon: Icon::App,
            buttons: Vec::new(),
            command_links: false,
            common: Vec::new(),
            default_button: 0,
            verification: None,
            expanded: None,
            footer: None,
            progress: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    Welcome,
    Confirm,
    Working,
    AskRestart,
    Done,
    Failed,
}

/// What the dialog should do after an event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    Nothing,
    /// Keep the dialog open (swallow a close/cancel).
    Block,
    Close,
    Navigate(PageSpec),
    Progress(u8, String),
}

enum Output {
    Installed(InstallReport),
    Uninstalled(UninstallReport),
    Restarted(Vec<String>),
}

#[derive(Default)]
struct JobState {
    progress: Option<Progress>,
    result: Option<Result<Output, String>>,
}

type Job = Arc<Mutex<JobState>>;

fn lock(job: &Job) -> std::sync::MutexGuard<'_, JobState> {
    job.lock().unwrap_or_else(PoisonError::into_inner)
}

pub struct Wizard {
    pub mode: Mode,
    pub stage: Stage,
    env: Arc<SetupEnv>,
    discord: Vec<InstallStatus>,
    add_to_discord: bool,
    purge: bool,
    job: Option<Job>,
    shown: Option<(u8, String)>,
    restart: Vec<DiscordInstall>,
    restart_declined: bool,
    app: Option<PathBuf>,
    warnings: Vec<String>,
    error: Option<String>,
    purged: bool,
    /// The running job restarts Discord (vs. installing/removing Veil).
    restarting: bool,
    /// The process exit code once the dialog closes.
    pub exit_code: i32,
}

/// User cancelled (MSI's ERROR_INSTALL_USEREXIT).
pub const EXIT_CANCELLED: i32 = 1602;

fn names(installs: &[DiscordInstall]) -> String {
    let n: Vec<&str> = installs.iter().map(|i| channel_label(i.channel)).collect();
    match n.len() {
        0 => String::new(),
        1 => n[0].to_string(),
        _ => format!("{} and {}", n[..n.len() - 1].join(", "), n[n.len() - 1]),
    }
}

impl Wizard {
    pub fn new(env: Arc<SetupEnv>, mode: Mode) -> Self {
        let discord = env.discord();
        Self {
            mode,
            stage: match mode {
                Mode::Install => Stage::Welcome,
                Mode::Uninstall => Stage::Confirm,
            },
            add_to_discord: true,
            env,
            discord,
            purge: false,
            job: None,
            shown: None,
            restart: Vec::new(),
            restart_declined: false,
            app: None,
            warnings: Vec::new(),
            error: None,
            purged: false,
            restarting: false,
            exit_code: EXIT_CANCELLED,
        }
    }

    pub fn env_arc(&self) -> Arc<SetupEnv> {
        Arc::clone(&self.env)
    }

    /// The page to open the dialog with.
    pub fn first_page(&self) -> PageSpec {
        self.page()
    }

    pub fn page(&self) -> PageSpec {
        match self.stage {
            Stage::Welcome => self.welcome(),
            Stage::Confirm => self.confirm(),
            Stage::Working => self.working(),
            Stage::AskRestart => self.ask_restart(),
            Stage::Done => self.done(),
            Stage::Failed => self.failed(),
        }
    }

    fn discord_summary(&self) -> String {
        if self.discord.is_empty() {
            return "No Discord found. You can share Veil's protected window in any app, and \
                    turn on the Discord integration later in the Veil app."
                .into();
        }
        let mut s = String::from("Found on this PC:");
        for d in &self.discord {
            s.push_str("\n\u{2022} ");
            s.push_str(&flow::describe(d));
        }
        s
    }

    fn welcome(&self) -> PageSpec {
        let ours = veil_inject::install::VERSION;
        let (instruction, verb) = match self.env.installed_version() {
            Some(v) if v == ours => (
                format!("Veil {ours} is already installed"),
                "Reinstall Veil",
            ),
            Some(_) => (format!("Update Veil to {ours}"), "Update Veil"),
            None => ("Install Veil".to_string(), "Install Veil"),
        };
        let mut p = PageSpec::new(
            instruction,
            format!(
                "Veil covers private things on your screen when you share it: in Discord, \
                 Zoom, Teams, OBS or any other app.\n\n{}",
                self.discord_summary()
            ),
        );
        p.buttons = vec![(
            ID_INSTALL,
            format!("{verb}\nFor your account only. No admin rights needed."),
        )];
        p.command_links = true;
        p.default_button = ID_INSTALL;
        p.common = vec![Common::Cancel];
        if !self.discord.is_empty() {
            p.verification = Some((
                "Add Veil to Discord (works alongside Vencord, BetterDiscord and others)".into(),
                self.add_to_discord,
            ));
        }
        let mut details = format!(
            "Installs to {}\nSettings live in {}",
            self.env.target.app_dir().display(),
            self.env.target.roaming_dir.display()
        );
        for d in &self.discord {
            details.push_str(&format!(
                "\n{}: {}",
                channel_label(d.install.channel),
                d.install.app_dir.display()
            ));
        }
        p.expanded = Some(details);
        p.footer = self.sandbox_note();
        p
    }

    fn sandbox_note(&self) -> Option<String> {
        self.env.sandbox.then(|| {
            format!(
                "Sandbox: only {} is changed.",
                self.env
                    .target
                    .discord_base
                    .parent()
                    .unwrap_or(&self.env.target.discord_base)
                    .display()
            )
        })
    }

    fn confirm(&self) -> PageSpec {
        let mut p = PageSpec::new(
            "Remove Veil?",
            "Veil will be removed from this PC and from every Discord build. Other Discord \
             mods, like Vencord or BetterDiscord, stay exactly as they are.",
        );
        p.buttons = vec![(ID_UNINSTALL, "Uninstall".into())];
        p.default_button = ID_UNINSTALL;
        p.common = vec![Common::Cancel];
        p.verification = Some(("Also remove my settings".into(), self.purge));
        p.footer = self.sandbox_note();
        p
    }

    fn working(&self) -> PageSpec {
        let title = if self.restarting {
            "Restarting Discord\u{2026}"
        } else {
            match self.mode {
                Mode::Install => "Installing Veil\u{2026}",
                Mode::Uninstall => "Removing Veil\u{2026}",
            }
        };
        let mut p = PageSpec::new(title, "Starting");
        p.progress = true;
        p.common = vec![Common::Cancel];
        p
    }

    fn ask_restart(&self) -> PageSpec {
        let mut p = PageSpec::new(
            "Discord needs to restart to finish.",
            format!(
                "Restart now? {} will close and open again.",
                names(&self.restart)
            ),
        );
        p.buttons = vec![
            (ID_RESTART, "Restart now".into()),
            (ID_LATER, "Later".into()),
        ];
        p.default_button = ID_RESTART;
        p
    }

    fn done(&self) -> PageSpec {
        let mut p = match self.mode {
            Mode::Install => {
                let mut content =
                    String::from("Veil runs in the background and protects your screen shares.");
                if self.add_to_discord && !self.discord.is_empty() {
                    if self.restart_declined {
                        content.push_str(&format!(
                            "\n\nVeil will load in {} the next time it starts.",
                            names(&self.restart)
                        ));
                    } else {
                        content.push_str("\n\nIn Discord, just Go Live as usual.");
                    }
                }
                if self.app.is_none() {
                    content.push_str(
                        "\n\nThe Veil app isn't part of this build; veil-cli.exe in the install \
                         folder can check on things.",
                    );
                }
                let mut p = PageSpec::new("Veil is installed", content);
                if self.app.is_some() {
                    p.buttons = vec![(ID_OPEN, "Open Veil".into())];
                    p.default_button = ID_OPEN;
                }
                p
            }
            Mode::Uninstall => {
                let mut content = String::from(
                    "Veil is gone from this PC and from Discord. Your other Discord mods weren't touched.",
                );
                content.push_str(if self.purged {
                    "\n\nYour settings were removed too."
                } else {
                    "\n\nYour settings were kept, in case you come back."
                });
                if self.restart_declined {
                    content.push_str(&format!(
                        "\n\nRestart {} to unload Veil completely.",
                        names(&self.restart)
                    ));
                }
                PageSpec::new("Veil was removed", content)
            }
        };
        if !self.warnings.is_empty() {
            p.icon = Icon::Warning;
            p.expanded = Some(self.warnings.join("\n"));
            p.footer = Some("Some steps had problems; see the details.".into());
        }
        p.common = vec![Common::Close];
        p
    }

    fn failed(&self) -> PageSpec {
        let instruction = match self.mode {
            Mode::Install => "Veil couldn't be installed",
            Mode::Uninstall => "Veil couldn't be removed",
        };
        let mut p = PageSpec::new(
            instruction,
            self.error
                .clone()
                .unwrap_or_else(|| "Something went wrong.".into()),
        );
        p.icon = Icon::Error;
        p.buttons = vec![(ID_RETRY, "Try again".into())];
        p.default_button = ID_RETRY;
        p.common = vec![Common::Close];
        p.footer = Some(format!(
            "A log is in {}",
            std::env::temp_dir().join("VeilSetup.log").display()
        ));
        p
    }

    pub fn verification(&mut self, checked: bool) {
        match self.stage {
            Stage::Welcome => self.add_to_discord = checked,
            Stage::Confirm => self.purge = checked,
            _ => {}
        }
    }

    fn go(&mut self, stage: Stage) -> Action {
        self.stage = stage;
        self.shown = None;
        Action::Navigate(self.page())
    }

    fn spawn(
        &mut self,
        work: impl FnOnce(&SetupEnv, &mut dyn FnMut(Progress)) -> Result<Output, String>
        + Send
        + 'static,
    ) {
        let job: Job = Arc::default();
        let env = Arc::clone(&self.env);
        let state = Arc::clone(&job);
        std::thread::spawn(move || {
            let mut report = |p: Progress| lock(&state).progress = Some(p);
            let result = work(&env, &mut report);
            lock(&state).result = Some(result);
        });
        self.job = Some(job);
    }

    fn start_main_job(&mut self) -> Action {
        self.warnings.clear();
        self.error = None;
        self.restart.clear();
        self.restart_declined = false;
        self.restarting = false;
        match self.mode {
            Mode::Install => {
                let discord = self.add_to_discord;
                self.spawn(move |env, p| flow::run_install(env, discord, p).map(Output::Installed));
            }
            Mode::Uninstall => {
                let purge = self.purge;
                self.purged = purge;
                self.spawn(move |env, p| {
                    flow::run_uninstall(env, purge, p).map(Output::Uninstalled)
                });
            }
        }
        self.go(Stage::Working)
    }

    pub fn button(&mut self, id: i32) -> Action {
        match (self.stage, id) {
            (Stage::Welcome, ID_INSTALL) | (Stage::Confirm, ID_UNINSTALL) => self.start_main_job(),
            (Stage::Welcome | Stage::Confirm, _) => {
                self.exit_code = EXIT_CANCELLED;
                Action::Close
            }
            (Stage::Working, _) => Action::Block,
            (Stage::AskRestart, ID_RESTART) => {
                let installs = self.restart.clone();
                self.restarting = true;
                self.spawn(move |env, p| {
                    Ok(Output::Restarted(flow::restart_discord(env, &installs, p)))
                });
                self.go(Stage::Working)
            }
            (Stage::AskRestart, _) => {
                self.restart_declined = true;
                self.go(Stage::Done)
            }
            (Stage::Done, ID_OPEN) => {
                if let Some(app) = &self.app {
                    flow::open_app(&self.env, app);
                }
                Action::Close
            }
            (Stage::Done, _) => Action::Close,
            (Stage::Failed, ID_RETRY) => {
                self.discord = self.env.discord();
                self.exit_code = 1;
                self.go(match self.mode {
                    Mode::Install => Stage::Welcome,
                    Mode::Uninstall => Stage::Confirm,
                })
            }
            (Stage::Failed, _) => {
                self.exit_code = 1;
                Action::Close
            }
        }
    }

    /// Called every ~200 ms. Reports progress and moves on when work finishes.
    pub fn tick(&mut self) -> Action {
        if self.stage != Stage::Working {
            return Action::Nothing;
        }
        let Some(job) = self.job.clone() else {
            return Action::Nothing;
        };
        let (progress, result) = {
            let mut s = lock(&job);
            (s.progress.clone(), s.result.take())
        };
        let Some(result) = result else {
            if let Some(p) = progress {
                let now = (p.percent, p.message.clone());
                if self.shown.as_ref() != Some(&now) {
                    self.shown = Some(now);
                    return Action::Progress(p.percent, p.message);
                }
            }
            return Action::Nothing;
        };
        self.job = None;
        match result {
            Ok(Output::Installed(r)) => {
                self.app = r.manifest.app_path.clone();
                self.warnings.extend(r.warnings.iter().cloned());
                for d in &r.discord {
                    if let DiscordAction::Failed(why) | DiscordAction::Skipped(why) = &d.action {
                        self.warnings
                            .push(format!("{}: {why}", channel_label(d.install.channel)));
                    }
                }
                self.after_main(r.needs_restart())
            }
            Ok(Output::Uninstalled(r)) => {
                self.warnings.extend(r.warnings.iter().cloned());
                self.after_main(r.needs_restart())
            }
            Ok(Output::Restarted(problems)) => {
                self.warnings.extend(problems);
                self.exit_code = 0;
                self.go(Stage::Done)
            }
            Err(e) => {
                flow::log(&format!("failed: {e}"));
                self.error = Some(e);
                self.exit_code = 1;
                self.go(Stage::Failed)
            }
        }
    }

    fn after_main(&mut self, restart: Vec<DiscordInstall>) -> Action {
        self.exit_code = 0;
        self.restart = restart;
        if self.restart.is_empty() {
            self.go(Stage::Done)
        } else {
            self.go(Stage::AskRestart)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::args::Args;
    use std::time::{Duration, Instant};
    use veil_inject::DiscordChannel;
    use veil_inject::fixture::{DiscordFixture, veil_bundle};

    fn env(dir: &std::path::Path, source: Option<PathBuf>) -> Arc<SetupEnv> {
        Arc::new(
            SetupEnv::new(&Args {
                sandbox: Some(dir.to_path_buf()),
                source,
                ..Default::default()
            })
            .unwrap(),
        )
    }

    /// Ticks until the wizard leaves the Working page.
    fn finish(w: &mut Wizard) -> Action {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            match w.tick() {
                Action::Navigate(p) => return Action::Navigate(p),
                _ if Instant::now() > deadline => panic!("job never finished"),
                _ => std::thread::sleep(Duration::from_millis(20)),
            }
        }
    }

    #[test]
    fn install_flow_with_discord() {
        let tmp = tempfile::tempdir().unwrap();
        let fx = DiscordFixture::at(tmp.path().join("Local"));
        let app = fx.install(DiscordChannel::Stable, "1.0.9271");
        fx.vencord(&app);
        let payload = veil_bundle(&tmp.path().join("payload"), true);
        let mut w = Wizard::new(env(tmp.path(), Some(payload)), Mode::Install);

        let first = w.first_page();
        assert_eq!(first.instruction, "Install Veil");
        assert!(first.content.contains("Discord 1.0.9271 (with Vencord)"));
        assert!(first.verification.as_ref().unwrap().1);
        assert_eq!(first.buttons[0].0, ID_INSTALL);

        let Action::Navigate(p) = w.button(ID_INSTALL) else {
            panic!()
        };
        assert!(p.progress);
        assert_eq!(
            w.button(ID_CANCEL),
            Action::Block,
            "can't cancel mid-install"
        );
        let Action::Navigate(done) = finish(&mut w) else {
            panic!()
        };
        // Sandbox: nothing is running, so no restart question.
        assert_eq!(done.instruction, "Veil is installed", "{done:?}");
        assert_eq!(done.buttons[0].0, ID_OPEN);
        assert_eq!(w.exit_code, 0);
        assert_eq!(w.button(ID_OPEN), Action::Close);

        // Second run offers a reinstall.
        let w2 = Wizard::new(w.env.clone(), Mode::Install);
        assert!(w2.first_page().instruction.contains("already installed"));
    }

    #[test]
    fn install_without_discord_checkbox() {
        let tmp = tempfile::tempdir().unwrap();
        let fx = DiscordFixture::at(tmp.path().join("Local"));
        let app = fx.install(DiscordChannel::Stable, "1.0.1");
        let payload = veil_bundle(&tmp.path().join("payload"), false);
        let mut w = Wizard::new(env(tmp.path(), Some(payload)), Mode::Install);
        w.verification(false);
        w.button(ID_INSTALL);
        let Action::Navigate(done) = finish(&mut w) else {
            panic!()
        };
        assert!(done.buttons.is_empty(), "no app, no Open button");
        let index = std::fs::read_to_string(fx.core_index(&app)).unwrap();
        assert!(!index.contains(veil_inject::LOADER_MARKER));
    }

    #[test]
    fn failure_then_retry() {
        let tmp = tempfile::tempdir().unwrap();
        let mut w = Wizard::new(
            env(tmp.path(), Some(tmp.path().join("missing"))),
            Mode::Install,
        );
        assert!(w.first_page().content.contains("No Discord found"));
        w.button(ID_INSTALL);
        let Action::Navigate(p) = finish(&mut w) else {
            panic!()
        };
        assert_eq!(p.icon, Icon::Error);
        assert!(p.content.contains("not a Veil bundle"), "{}", p.content);
        assert_eq!(w.exit_code, 1);
        assert!(matches!(w.button(ID_RETRY), Action::Navigate(_)));
        assert_eq!(w.stage, Stage::Welcome);
        assert_eq!(w.button(ID_CANCEL), Action::Close);
    }

    #[test]
    fn restart_question_paths() {
        let tmp = tempfile::tempdir().unwrap();
        let mut w = Wizard::new(env(tmp.path(), None), Mode::Install);
        let fake = DiscordInstall {
            channel: DiscordChannel::Canary,
            root: tmp.path().join("DiscordCanary"),
            app_dir: tmp.path().join("DiscordCanary").join("app-1.0.1"),
            version: "1.0.1".into(),
            core_index: None,
        };
        let Action::Navigate(ask) = w.after_main(vec![fake.clone()]) else {
            panic!()
        };
        assert_eq!(ask.instruction, "Discord needs to restart to finish.");
        assert!(ask.content.starts_with("Restart now?"));
        assert!(ask.content.contains("Discord Canary"));
        // "Later" goes to Done and says when Veil will load.
        let Action::Navigate(done) = w.button(ID_LATER) else {
            panic!()
        };
        assert_eq!(w.stage, Stage::Done);
        let _ = done;

        // "Restart now" runs a job (no-op processes in the sandbox).
        let mut w = Wizard::new(env(tmp.path(), None), Mode::Install);
        w.after_main(vec![fake]);
        let Action::Navigate(working) = w.button(ID_RESTART) else {
            panic!()
        };
        assert_eq!(working.instruction, "Restarting Discord\u{2026}");
        let Action::Navigate(done) = finish(&mut w) else {
            panic!()
        };
        assert_eq!(w.stage, Stage::Done);
        assert_eq!(
            done.icon,
            Icon::Warning,
            "restart failed: no Update.exe in the fake"
        );
    }

    #[test]
    fn uninstall_flow_with_purge() {
        let tmp = tempfile::tempdir().unwrap();
        let e = env(tmp.path(), None);
        std::fs::create_dir_all(&e.target.roaming_dir).unwrap();
        std::fs::write(e.target.config_path(), b"{}").unwrap();
        let mut w = Wizard::new(e.clone(), Mode::Uninstall);
        let first = w.first_page();
        assert_eq!(first.instruction, "Remove Veil?");
        assert_eq!(
            first.verification,
            Some(("Also remove my settings".into(), false))
        );
        w.verification(true);
        w.button(ID_UNINSTALL);
        let Action::Navigate(done) = finish(&mut w) else {
            panic!()
        };
        assert_eq!(done.instruction, "Veil was removed");
        assert!(done.content.contains("settings were removed"));
        assert!(!e.target.roaming_dir.exists());
        assert_eq!(w.exit_code, 0);
    }

    #[test]
    fn names_join() {
        let i = |c| DiscordInstall {
            channel: c,
            root: PathBuf::new(),
            app_dir: PathBuf::new(),
            version: String::new(),
            core_index: None,
        };
        assert_eq!(names(&[i(DiscordChannel::Stable)]), "Discord");
        assert_eq!(
            names(&[
                i(DiscordChannel::Stable),
                i(DiscordChannel::Ptb),
                i(DiscordChannel::Canary)
            ]),
            "Discord, Discord PTB and Discord Canary"
        );
    }
}
