use anyhow::{anyhow, Context, Result};
use serde::{Deserialize, Serialize};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub const DEFAULT_COMMIT_PREFIX: &str = "plan:";
pub const LOCAL_CONFIG_FILENAME: &str = ".dotplan.toml";
const UNDO_SNAPSHOT_FILENAME: &str = ".dotplan-undo.json";
const LOCK_TIMEOUT: Duration = Duration::from_secs(5);
const STALE_LOCK_AGE: Duration = Duration::from_secs(30);
static ATOMIC_SEQ: AtomicU64 = AtomicU64::new(0);

/// Cross-platform advisory lockfile (`<dir>/.<filename>.lock`) serializing concurrent
/// read-modify-write updates from multiple CLI, TUI, and MCP agent processes.
pub struct PlanLock {
    lock_path: PathBuf,
}

impl PlanLock {
    pub fn acquire(plan_path: &Path) -> Result<Self> {
        let parent = match plan_path.parent() {
            Some(p) if !p.as_os_str().is_empty() => p,
            _ => Path::new("."),
        };
        fs::create_dir_all(parent)
            .with_context(|| format!("failed to create directory {}", parent.display()))?;

        let file_name = plan_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("plan.txt");
        let lock_path = parent.join(format!(".{file_name}.lock"));
        let deadline = Instant::now() + LOCK_TIMEOUT;

        loop {
            match OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&lock_path)
            {
                Ok(mut f) => {
                    let _ = writeln!(f, "pid={}", std::process::id());
                    return Ok(Self { lock_path });
                }
                Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
                    if let Ok(meta) = fs::metadata(&lock_path) {
                        if let Ok(modified) = meta.modified() {
                            if modified.elapsed().unwrap_or_default() >= STALE_LOCK_AGE {
                                let _ = fs::remove_file(&lock_path);
                                continue;
                            }
                        }
                    }
                    if Instant::now() >= deadline {
                        return Err(anyhow!(
                            "timed out waiting for lock {} (another dotplan process may be writing)",
                            lock_path.display()
                        ));
                    }
                    std::thread::sleep(Duration::from_millis(15));
                }
                Err(err) => {
                    return Err(err).with_context(|| {
                        format!("failed to acquire lock {}", lock_path.display())
                    });
                }
            }
        }
    }
}

impl Drop for PlanLock {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.lock_path);
    }
}

/// Atomically write UTF-8 text to `path` via a sibling temp file + `sync_all()` + rename.
/// Guarantees concurrent CLI, TUI, and MCP agent writers can never leave a half-written file.
pub fn write_file_atomic(path: &Path, content: &str) -> Result<()> {
    let parent = match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    };
    fs::create_dir_all(parent)
        .with_context(|| format!("failed to create parent directory {}", parent.display()))?;

    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("dotplan");
    let pid = std::process::id();
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let seq = ATOMIC_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_path = parent.join(format!(".{file_name}.tmp-{pid}-{nanos}-{seq}"));

    let write_res = (|| -> Result<()> {
        let mut f = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp_path)
            .with_context(|| format!("failed to create temp file {}", tmp_path.display()))?;
        f.write_all(content.as_bytes())
            .with_context(|| format!("failed to write temp file {}", tmp_path.display()))?;
        f.sync_all()
            .with_context(|| format!("failed to flush temp file {}", tmp_path.display()))?;
        Ok(())
    })();

    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }

    if let Err(err) = fs::rename(&tmp_path, path) {
        #[cfg(windows)]
        {
            // On Windows, if another process briefly held a read handle, retry once after removing target.
            if path.exists() {
                let _ = fs::remove_file(path);
                if fs::rename(&tmp_path, path).is_ok() {
                    return Ok(());
                }
            }
        }
        let _ = fs::remove_file(&tmp_path);
        return Err(err).with_context(|| format!("failed to atomically replace {}", path.display()));
    }

    Ok(())
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct UndoSnapshot {
    pub plan_path: PathBuf,
    pub previous_content: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_entry_line: Option<String>,
}

impl UndoSnapshot {
    pub fn path_for_config(config_path: &Path) -> PathBuf {
        match config_path.parent() {
            Some(dir) if !dir.as_os_str().is_empty() => dir.join(UNDO_SNAPSHOT_FILENAME),
            _ => PathBuf::from(UNDO_SNAPSHOT_FILENAME),
        }
    }

    pub fn load(config_path: &Path) -> Option<Self> {
        let path = Self::path_for_config(config_path);
        let raw = fs::read_to_string(path).ok()?;
        serde_json::from_str(&raw).ok()
    }

    pub fn save(&self, config_path: &Path) -> Result<()> {
        let path = Self::path_for_config(config_path);
        let json = serde_json::to_string_pretty(self)
            .context("failed to serialize undo snapshot")?;
        write_file_atomic(&path, &json)
            .with_context(|| format!("failed to write undo snapshot to {}", path.display()))?;
        Ok(())
    }
}

/// Walk upward from the current working directory looking for a repo-local `.dotplan.toml`.
pub fn discover_local_config() -> Option<PathBuf> {
    let mut dir = std::env::current_dir().ok()?;
    loop {
        let candidate = dir.join(LOCAL_CONFIG_FILENAME);
        if candidate.is_file() {
            return Some(candidate);
        }
        if !dir.pop() {
            return None;
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Config {
    /// Path to the local plan.txt inside the website/git repo.
    pub plan_path: PathBuf,

    /// Optional path to a 1-line status file (e.g., OBS stream overlays or widgets).
    /// Updated automatically whenever `dotplan project` is called.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status_file: Option<PathBuf>,

    /// Default commit message prefix for `dotplan push`.
    #[serde(default = "default_commit_prefix")]
    pub commit_prefix: String,

    /// Optional default SSH handle / footer stamp for `dotplan card` & TUI `C`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card_handle: Option<String>,

    /// Optional default CRT phosphor theme (`green`, `amber`, `ice`) for `dotplan card` & TUI `C`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card_theme: Option<String>,
}

fn default_commit_prefix() -> String {
    DEFAULT_COMMIT_PREFIX.to_string()
}

impl Config {
    pub fn load(path: &Path) -> Result<Self> {
        if !path.exists() {
            return Err(anyhow!(
                "config file not found at {} — run `dotplan init` first (or pass --plan-path)",
                path.display()
            ));
        }

        let raw = fs::read_to_string(path)
            .with_context(|| format!("failed to read config at {}", path.display()))?;
        let mut cfg: Config = toml::from_str(&raw)
            .with_context(|| format!("failed to parse config at {}", path.display()))?;

        cfg.plan_path = resolve_config_relative(path, &cfg.plan_path);
        cfg.status_file = cfg
            .status_file
            .map(|p| resolve_config_relative(path, &p));
        Ok(cfg)
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        let rendered = toml::to_string_pretty(self).context("failed to serialize config")?;
        write_file_atomic(path, &rendered)
            .with_context(|| format!("failed to write config to {}", path.display()))?;
        Ok(())
    }
}

/// Intuitive default location for `plan.txt` when the user does not specify `--plan-path`:
/// - Windows: `Documents\dotplan\plan.txt` (easy to find in File Explorer)
/// - macOS / Linux: `~/plan.txt`
pub fn default_plan_path() -> PathBuf {
    #[cfg(windows)]
    {
        if let Some(docs) = dirs::document_dir() {
            return docs.join("dotplan").join("plan.txt");
        }
        if let Some(home) = dirs::home_dir() {
            return home.join("dotplan").join("plan.txt");
        }
        PathBuf::from("plan.txt")
    }
    #[cfg(not(windows))]
    {
        if let Some(home) = dirs::home_dir() {
            return home.join("plan.txt");
        }
        PathBuf::from("plan.txt")
    }
}

/// Resolve the default config path:
/// - `$XDG_CONFIG_HOME/dotplan/config.toml` if set
/// - Windows: `%APPDATA%\dotplan\config.toml` (falling back to `~/.config/dotplan/config.toml`)
/// - macOS / Linux: `~/.config/dotplan/config.toml`
pub fn default_config_path() -> Result<PathBuf> {
    if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME") {
        if !xdg.trim().is_empty() {
            return Ok(PathBuf::from(xdg).join("dotplan").join("config.toml"));
        }
    }

    #[cfg(windows)]
    {
        if let Some(cfg_dir) = dirs::config_dir() {
            return Ok(cfg_dir.join("dotplan").join("config.toml"));
        }
    }

    if let Some(home) = dirs::home_dir() {
        return Ok(home.join(".config").join("dotplan").join("config.toml"));
    }

    if let Some(cfg_dir) = dirs::config_dir() {
        return Ok(cfg_dir.join("dotplan").join("config.toml"));
    }

    Err(anyhow!(
        "could not determine home or config directory; specify --config explicitly"
    ))
}

fn resolve_config_relative(config_path: &Path, raw: &Path) -> PathBuf {
    let expanded = expand_tilde(raw);
    if expanded.is_absolute() {
        return expanded;
    }
    if config_path
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n == LOCAL_CONFIG_FILENAME)
    {
        if let Some(parent) = config_path.parent() {
            if !parent.as_os_str().is_empty() {
                return parent.join(expanded);
            }
        }
    }
    expanded
}

/// Expand a leading `~`, `~/`, or `~\` using the current user's home directory.
pub fn expand_tilde(path: &Path) -> PathBuf {
    let Some(raw) = path.to_str() else {
        return path.to_path_buf();
    };

    if raw == "~" {
        if let Some(home) = dirs::home_dir() {
            return home;
        }
    } else if let Some(rest) = raw.strip_prefix("~/").or_else(|| raw.strip_prefix("~\\")) {
        if let Some(home) = dirs::home_dir() {
            return home.join(rest);
        }
    }

    path.to_path_buf()
}

/// Resolve a potentially relative path against the current working directory.
pub fn absolutize(path: &Path) -> Result<PathBuf> {
    let expanded = expand_tilde(path);
    if expanded.is_absolute() {
        Ok(expanded)
    } else {
        Ok(std::env::current_dir()
            .context("failed to read current working directory")?
            .join(expanded))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn roundtrip_config_save_and_load() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("dotplan").join("config.toml");

        let cfg = Config {
            plan_path: PathBuf::from("/tmp/site/public/plan.txt"),
            status_file: Some(PathBuf::from("/tmp/obs/status.txt")),
            commit_prefix: "plan:".to_string(),
            card_handle: Some("ssh alice@plan.dotplan.sh".to_string()),
            card_theme: Some("amber".to_string()),
        };

        cfg.save(&path).unwrap();
        let loaded = Config::load(&path).unwrap();
        assert_eq!(loaded, cfg);
    }

    #[test]
    fn config_defaults_commit_prefix_when_omitted() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("config.toml");
        fs::write(&path, "plan_path = \"/tmp/plan.txt\"\n").unwrap();

        let loaded = Config::load(&path).unwrap();
        assert_eq!(loaded.plan_path, PathBuf::from("/tmp/plan.txt"));
        assert_eq!(loaded.status_file, None);
        assert_eq!(loaded.commit_prefix, "plan:");
    }

    #[test]
    fn atomic_write_replaces_file_cleanly_with_no_leftover_temps() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("plan.txt");
        write_file_atomic(&path, "v1\n").unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "v1\n");

        write_file_atomic(&path, "v2\n").unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "v2\n");

        let entries: Vec<_> = fs::read_dir(dir.path()).unwrap().collect();
        assert_eq!(entries.len(), 1);
    }

    #[test]
    fn plan_lock_serializes_concurrent_writers_losslessly() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("plan.txt");
        write_file_atomic(&path, "0\n").unwrap();

        let mut handles = Vec::new();
        for i in 0..8 {
            let p = path.clone();
            handles.push(std::thread::spawn(move || {
                let _lock = PlanLock::acquire(&p).unwrap();
                let mut cur = fs::read_to_string(&p).unwrap();
                cur.push_str(&format!("writer-{i}\n"));
                write_file_atomic(&p, &cur).unwrap();
            }));
        }
        for h in handles {
            h.join().unwrap();
        }

        let final_text = fs::read_to_string(&path).unwrap();
        for i in 0..8 {
            assert!(final_text.contains(&format!("writer-{i}\n")));
        }
        // Lockfile must be cleaned up on drop.
        assert!(!dir.path().join(".plan.txt.lock").exists());
    }
}
