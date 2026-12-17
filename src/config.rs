use anyhow::{anyhow, Context, Result};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

pub const DEFAULT_COMMIT_PREFIX: &str = "plan:";
pub const LOCAL_CONFIG_FILENAME: &str = ".dotplan.toml";
const UNDO_SNAPSHOT_FILENAME: &str = ".dotplan-undo.json";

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
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent).with_context(|| {
                    format!("failed to create undo snapshot directory {}", parent.display())
                })?;
            }
        }
        let json = serde_json::to_string_pretty(self)
            .context("failed to serialize undo snapshot")?;
        fs::write(&path, json)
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
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent).with_context(|| {
                    format!("failed to create config directory {}", parent.display())
                })?;
            }
        }

        let rendered = toml::to_string_pretty(self).context("failed to serialize config")?;
        fs::write(path, rendered)
            .with_context(|| format!("failed to write config to {}", path.display()))?;
        Ok(())
    }
}

/// Resolve the default config path: `$XDG_CONFIG_HOME/dotplan/config.toml` if set,
/// otherwise `~/.config/dotplan/config.toml`.
pub fn default_config_path() -> Result<PathBuf> {
    if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME") {
        if !xdg.trim().is_empty() {
            return Ok(PathBuf::from(xdg).join("dotplan").join("config.toml"));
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

/// Expand a leading `~` or `~/` using the current user's home directory.
pub fn expand_tilde(path: &Path) -> PathBuf {
    let Some(raw) = path.to_str() else {
        return path.to_path_buf();
    };

    if raw == "~" {
        if let Some(home) = dirs::home_dir() {
            return home;
        }
    } else if let Some(rest) = raw.strip_prefix("~/") {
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
}
