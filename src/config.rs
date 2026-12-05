use anyhow::{bail, Context, Result};
use chrono::Local;
use nix::unistd::Uid;
use serde::{Deserialize, Serialize};
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::Path;

pub fn shin_conf_path() -> String {
    std::env::var("SHIN_CONF").unwrap_or_else(|_| "/etc/shin.conf".to_string())
}

pub fn shin_log_path() -> String {
    std::env::var("SHIN_LOG").unwrap_or_else(|_| "/var/log/shin.log".to_string())
}

pub fn pacman_conf_path() -> String {
    std::env::var("SHIN_PACMAN_CONF").unwrap_or_else(|_| "/etc/pacman.conf".to_string())
}

pub fn pacman_sync_dir() -> String {
    std::env::var("SHIN_SYNC_DIR").unwrap_or_else(|_| "/var/lib/pacman/sync".to_string())
}
pub const DEFAULT_SYNC_TTL_SECS: u64 = 6 * 3600;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ShinConfig {
    pub sync_ttl_secs: u64,
    pub enabled_repos: Vec<String>,
    pub priority: Vec<String>,
    pub blackarch_prompted: bool,
    pub chaotic_prompted: bool,
}

impl Default for ShinConfig {
    fn default() -> Self {
        Self {
            sync_ttl_secs: DEFAULT_SYNC_TTL_SECS,
            enabled_repos: detect_pacman_repos().unwrap_or_else(|_| {
                vec![
                    "core".to_string(),
                    "extra".to_string(),
                    "multilib".to_string(),
                    "aur".to_string(),
                ]
            }),
            priority: vec![
                "arch".to_string(),
                "chaotic-aur".to_string(),
                "blackarch".to_string(),
                "aur".to_string(),
            ],
            blackarch_prompted: false,
            chaotic_prompted: false,
        }
    }
}

impl ShinConfig {
    pub fn load() -> Result<Self> {
        let mut cfg = if Path::new(&shin_conf_path()).exists() {
            let raw = fs::read_to_string(shin_conf_path())
                .with_context(|| format!("Failed to read {}", shin_conf_path()))?;
            toml::from_str::<ShinConfig>(&raw)
                .with_context(|| format!("Failed to parse {}", shin_conf_path()))?
        } else {
            let default_cfg = Self::default();
            if Uid::effective().is_root() {
                let _ = default_cfg.save();
            }
            default_cfg
        };

        if let Ok(pacman_repos) = detect_pacman_repos() {
            for repo in pacman_repos {
                if !cfg.enabled_repos.contains(&repo) {
                    cfg.enabled_repos.push(repo);
                }
            }
        }
        if !cfg.enabled_repos.iter().any(|r| r == "aur") {
            cfg.enabled_repos.push("aur".to_string());
        }

        Ok(cfg)
    }

    pub fn save(&self) -> Result<()> {
        let serialized = toml::to_string_pretty(self).context("Failed to serialize shin.conf")?;
        write_root_file(&shin_conf_path(), &serialized, false)
    }

    pub fn ensure_blackarch_enabled(&mut self) -> Result<bool> {
        if has_pacman_repo("blackarch")? {
            if !self.enabled_repos.iter().any(|r| r == "blackarch") {
                self.enabled_repos.push("blackarch".to_string());
            }
            if !self.blackarch_prompted {
                self.blackarch_prompted = true;
                let _ = self.save();
            }
            crate::trust::bootstrap_repo_keyring("blackarch")?;
            return Ok(true);
        }

        if self.blackarch_prompted {
            return Ok(false);
        }

        let accepted = prompt_yes_no("Enable BlackArch? [Y/n] ")?;
        self.blackarch_prompted = true;

        if !accepted {
            let _ = self.save();
            let _ = log_event("REPO", "User declined enabling BlackArch repository");
            return Ok(false);
        }

        let block = "\n[blackarch]\nServer = https://www.mirrorservice.org/sites/blackarch.org/blackarch/$repo/os/$arch\n";
        write_root_file(&pacman_conf_path(), block, true)
            .context("Failed to append [blackarch] to /etc/pacman.conf")?;

        if !self.enabled_repos.iter().any(|r| r == "blackarch") {
            self.enabled_repos.push("blackarch".to_string());
        }
        self.save()?;
        crate::trust::bootstrap_repo_keyring("blackarch")?;
        let _ = log_event("REPO", "Enabled BlackArch repository in /etc/pacman.conf");
        Ok(true)
    }

    pub fn ensure_chaotic_enabled(&mut self) -> Result<bool> {
        if has_pacman_repo("chaotic-aur")? {
            if !self.enabled_repos.iter().any(|r| r == "chaotic-aur") {
                self.enabled_repos.push("chaotic-aur".to_string());
            }
            if !self.chaotic_prompted {
                self.chaotic_prompted = true;
                let _ = self.save();
            }
            crate::trust::bootstrap_repo_keyring("chaotic-aur")?;
            return Ok(true);
        }

        if self.chaotic_prompted {
            return Ok(false);
        }

        let accepted = prompt_yes_no("Enable Chaotic-AUR? [Y/n] ")?;
        self.chaotic_prompted = true;

        if !accepted {
            let _ = self.save();
            let _ = log_event("REPO", "User declined enabling Chaotic-AUR repository");
            return Ok(false);
        }

        let block = "\n[chaotic-aur]\nInclude = /etc/pacman.d/chaotic-mirrorlist\n";
        write_root_file(&pacman_conf_path(), block, true)
            .context("Failed to append [chaotic-aur] to /etc/pacman.conf")?;

        if !self.enabled_repos.iter().any(|r| r == "chaotic-aur") {
            self.enabled_repos.push("chaotic-aur".to_string());
        }
        self.save()?;
        crate::trust::bootstrap_repo_keyring("chaotic-aur")?;
        let _ = log_event("REPO", "Enabled Chaotic-AUR repository in /etc/pacman.conf");
        Ok(true)
    }
}

pub fn log_event(category: &str, message: &str) -> Result<()> {
    let timestamp = Local::now().format("%Y-%m-%d %H:%M:%S");
    let line = format!("[{}] [{}] {}\n", timestamp, category, message);

    if Uid::effective().is_root() {
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(shin_log_path())
            .with_context(|| format!("Failed to open {}", shin_log_path()))?;
        file.write_all(line.as_bytes())?;
        Ok(())
    } else {
        write_root_file(&shin_log_path(), &line, true)
    }
}

fn detect_pacman_repos() -> Result<Vec<String>> {
    let content = fs::read_to_string(pacman_conf_path())
        .with_context(|| format!("Failed to read {}", pacman_conf_path()))?;
    let mut repos = Vec::new();
    for raw_line in content.lines() {
        let line = raw_line.trim();
        if line.starts_with('[') && line.ends_with(']') {
            let section = &line[1..line.len() - 1];
            if section != "options" && !section.is_empty() {
                repos.push(section.to_string());
            }
        }
    }
    Ok(repos)
}

fn has_pacman_repo(repo_name: &str) -> Result<bool> {
    let repos = detect_pacman_repos()?;
    Ok(repos.iter().any(|r| r == repo_name))
}

fn prompt_yes_no(prompt: &str) -> Result<bool> {
    print!("{}", prompt);
    io::stdout().flush()?;
    let mut input = String::new();
    io::stdin().read_line(&mut input)?;
    let trimmed = input.trim();
    Ok(trimmed.is_empty() || trimmed.eq_ignore_ascii_case("y") || trimmed.eq_ignore_ascii_case("yes"))
}

fn write_root_file(path: &str, content: &str, append: bool) -> Result<()> {
    if Uid::effective().is_root() {
        let mut opts = OpenOptions::new();
        opts.create(true).write(true);
        if append {
            opts.append(true);
        } else {
            opts.truncate(true);
        }
        let mut file = opts
            .open(path)
            .with_context(|| format!("Failed to open {}", path))?;
        file.write_all(content.as_bytes())?;
        return Ok(());
    }

    let mut cmd = crate::config::sudo_cmd();
    cmd.arg("tee");
    if append {
        cmd.arg("-a");
    }
    cmd.arg(path)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null());

    let mut child = cmd
        .spawn()
        .with_context(|| format!("Failed to invoke sudo tee for {}", path))?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(content.as_bytes())?;
    }
    let status = child.wait()?;
    if !status.success() {
        bail!("sudo tee failed writing to {}", path);
    }
    Ok(())
}

/// Env-overridable sudo command (set $SHIN_SUDO for doas/run0/sudo-rs).
pub fn sudo_cmd() -> std::process::Command {
    let bin = std::env::var("SHIN_SUDO").unwrap_or_else(|_| "sudo".to_string());
    std::process::Command::new(bin)
}

/// Env-overridable pacman RootDir.
pub fn pacman_root() -> String {
    std::env::var("SHIN_ROOT").unwrap_or_else(|_| "/".to_string())
}

/// Env-overridable pacman DBPath.
pub fn pacman_dbpath() -> String {
    std::env::var("SHIN_DBPATH").unwrap_or_else(|_| "/var/lib/pacman".to_string())
}

/// Resolve $HOME, failing loudly if unset (no silent fallback).
pub fn home_dir() -> anyhow::Result<String> {
    std::env::var("HOME").map_err(|_| anyhow::anyhow!("HOME is not set"))
}
