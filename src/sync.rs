use crate::config::{log_event, pacman_conf_path, pacman_sync_dir, ShinConfig};
use anyhow::{bail, Context, Result};
use nix::unistd::Uid;
use std::fs;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, SystemTime};

pub fn is_repo_stale(repo: &str, ttl_secs: u64) -> Result<bool> {
    let db_path = Path::new(&pacman_sync_dir()).join(format!("{}.db", repo));
    if !db_path.exists() {
        return Ok(true);
    }

    let metadata = fs::metadata(&db_path)
        .with_context(|| format!("Failed to read metadata for {}", db_path.display()))?;
    let mtime = metadata
        .modified()
        .with_context(|| format!("Failed to read mtime for {}", db_path.display()))?;

    let age = SystemTime::now()
        .duration_since(mtime)
        .unwrap_or(Duration::from_secs(0));

    Ok(age > Duration::from_secs(ttl_secs))
}

pub fn lazy_sync_repo(repo: &str, cfg: &ShinConfig) -> Result<()> {
    if repo == "aur" {
        return Ok(());
    }

    if !is_repo_stale(repo, cfg.sync_ttl_secs)? {
        println!("shin: {} db is fresh, skipping sync", repo);
        return Ok(());
    }

    println!("shin: syncing {}...", repo);

    let single_repo_conf = build_single_repo_pacman_conf(repo)?;

    // Symlink-safe temp file: O_EXCL create + unpredictable suffix + 0600 perms.
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let tmp_conf_path = format!(
        "/tmp/shin-sync-{}-{}-{}.conf",
        repo,
        std::process::id(),
        nonce
    );
    let mut f = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&tmp_conf_path)
        .with_context(|| format!("Failed to create temporary config {}", tmp_conf_path))?;
    f.write_all(single_repo_conf.as_bytes())
        .with_context(|| format!("Failed to write temporary config {}", tmp_conf_path))?;
    drop(f);

    let status = run_pacman(&["-Sy", "--config", &tmp_conf_path]);
    let _ = fs::remove_file(&tmp_conf_path);

    let exit_status = status?;
    if !exit_status.success() {
        bail!("pacman -Sy failed while syncing repository '{}'", repo);
    }

    let _ = log_event("SYNC", &format!("Synced repository '{}'", repo));
    Ok(())
}

pub fn lazy_sync_for_target(repos: &[&str], cfg: &ShinConfig) -> Result<()> {
    for &repo in repos {
        lazy_sync_repo(repo, cfg)?;
    }
    Ok(())
}

pub fn full_sync_all(cfg: &ShinConfig) -> Result<()> {
    let _ = cfg;
    println!("shin: performing full system sync and upgrade (-Syu)...");
    let status = run_pacman(&["-Syu"])?;
    if !status.success() {
        bail!("pacman -Syu failed");
    }
    let _ = log_event("SYNC", "Completed full system sync and upgrade (-Syu)");
    Ok(())
}

fn run_pacman(args: &[&str]) -> Result<std::process::ExitStatus> {
    let mut cmd = if Uid::effective().is_root() {
        let mut c = Command::new("pacman");
        c.args(args);
        c
    } else {
        let mut c = crate::config::sudo_cmd();
        c.arg("pacman").args(args);
        c
    };

    cmd.stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .status()
        .context("Failed to execute pacman")
}

fn build_single_repo_pacman_conf(target_repo: &str) -> Result<String> {
    let raw = fs::read_to_string(&pacman_conf_path())
        .with_context(|| format!("Failed to read {}", pacman_conf_path()))?;

    let mut out = String::new();
    let mut current_section = String::new();
    let mut found_target = false;

    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') && trimmed.len() > 2 {
            current_section = trimmed[1..trimmed.len() - 1].to_string();
            if current_section == "options" || current_section == target_repo {
                if current_section == target_repo {
                    found_target = true;
                }
                out.push_str(line);
                out.push('\n');
            }
            continue;
        }

        if current_section == "options" || current_section == target_repo {
            out.push_str(line);
            out.push('\n');
        }
    }

    if !found_target {
        bail!(
            "Repository '[{}]' not found in {}",
            target_repo,
            pacman_conf_path()
        );
    }

    Ok(out)
}
