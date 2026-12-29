//! Only explicit, bounded application events enter this sink.
use super::file::LogFile;
use std::{
    fmt, fs,
    io::Write,
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
};
use time::{OffsetDateTime, macros::format_description};

static LOG: OnceLock<Sink> = OnceLock::new();
const LEVELS: [&str; 6] = ["off", "error", "warn", "info", "debug", "trace"];

pub fn init() {
    let Some(config) = std::env::var_os("SLEDTEAM_CONFIG_ROOT")
        .map(PathBuf::from)
        .or_else(|| {
            let home = std::env::var_os("HOME").map(PathBuf::from)?;
            #[cfg(target_os = "macos")]
            return Some(home.join("Library/Preferences/sledteam"));
            #[cfg(not(target_os = "macos"))]
            Some(home.join(".config/sledteam"))
        })
    else {
        return;
    };
    if !config.is_absolute() {
        return;
    }
    // The managed launcher supplies the configuration root even after detaching.
    let Some(manifest) = fs::read(config.join("host/install.manifest.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
    else {
        return;
    };
    let topology = &manifest["topology"];
    if manifest["schema_version"] != 3
        || topology["config_root"].as_str().map(Path::new) != Some(config.as_path())
    {
        return;
    }
    if let Some(state) = topology["state_root"]
        .as_str()
        .map(Path::new)
        .filter(|p| p.is_absolute())
    {
        let _ = LOG.set(Sink::new(&config, state, "tiny"));
    }
}

pub fn record(level: &'static str, message: fmt::Arguments<'_>) {
    if let Some(sink) = LOG.get() {
        sink.record(level, message);
    }
}

struct Sink {
    actor: &'static str,
    threshold: usize,
    directory: PathBuf,
    // Make one reservation attempt after filtering, even under concurrent first use.
    writer: OnceLock<Option<Mutex<LogFile>>>,
}

fn severity(name: &str) -> Option<usize> {
    LEVELS.iter().position(|&level| level == name)
}

impl Sink {
    fn new(config: &Path, state: &Path, actor: &'static str) -> Self {
        let document = fs::read_to_string(config.join("config.toml"))
            .ok()
            .and_then(|text| text.parse::<toml::Table>().ok())
            .unwrap_or_default();
        let policy = document.get("logging");
        let level = |value: Option<&toml::Value>| value?.as_str().and_then(severity);
        let threshold = level(policy.and_then(|p| p.get("overrides")?.get(actor)))
            .or_else(|| level(policy?.get("level")))
            .unwrap_or(3);
        Self {
            actor,
            threshold,
            directory: state.join("logs"),
            writer: OnceLock::default(),
        }
    }

    fn record(&self, level: &str, message: fmt::Arguments<'_>) {
        if !matches!(severity(level), Some(n) if n > 0 && n <= self.threshold) {
            return;
        }
        let Some(writer) = self
            .writer
            .get_or_init(|| LogFile::open(&self.directory).ok().map(Mutex::new))
        else {
            return;
        };
        let Ok(mut file) = writer.lock() else { return };
        let Ok(timestamp) = OffsetDateTime::now_utc().format(format_description!(
            "[year]-[month]-[day]T[hour]:[minute]:[second].[subsecond digits:3]Z"
        )) else {
            return;
        };
        let message = message
            .to_string()
            .replace('\r', "\\r")
            .replace('\n', "\\n");
        let mut end = if message.len() > 64 * 1024 {
            64 * 1024 - " [truncated]".len()
        } else {
            message.len()
        };
        while !message.is_char_boundary(end) {
            end -= 1;
        }
        let suffix = if end < message.len() {
            " [truncated]"
        } else {
            ""
        };
        let line = format!(
            "{timestamp} {} {} pid={} {}{suffix}\n",
            level.to_ascii_uppercase(),
            self.actor,
            std::process::id(),
            &message[..end]
        );
        let _ = file.write_all(line.as_bytes());
    }
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
