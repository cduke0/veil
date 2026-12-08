//! Local logs only. Debug builds log to stderr; release builds to
//! `%LOCALAPPDATA%\Veil\logs\app.log.<date>`. Never screen content, titles,
//! URLs or config word lists. Filter with `RUST_LOG` (default `info`).

use tracing_appender::non_blocking::WorkerGuard;
use tracing_subscriber::EnvFilter;

/// Keep the returned guard alive for the life of the process (it flushes the
/// file writer on drop).
pub fn init() -> Option<WorkerGuard> {
    let filter = || EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    if !cfg!(debug_assertions) {
        let dir = crate::paths::AppPaths::from_env().logs;
        if std::fs::create_dir_all(&dir).is_ok() {
            let (writer, guard) =
                tracing_appender::non_blocking(tracing_appender::rolling::daily(dir, "app.log"));
            let _ = tracing_subscriber::fmt()
                .with_env_filter(filter())
                .with_ansi(false)
                .with_writer(writer)
                .try_init();
            return Some(guard);
        }
    }
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter())
        .with_writer(std::io::stderr)
        .try_init();
    None
}
