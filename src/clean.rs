use crate::config::log_event;
use anyhow::{Context, Result};
use nix::unistd::Uid;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub fn clean_caches(deep: bool) -> Result<()> {
    clear_shin_build_cache()?;
    clean_partial_pacman_downloads();

    let pacman_flag = if deep { "-Scc" } else { "-Sc" };
    println!("shin: running pacman {}...", pacman_flag);

    let mut cmd = if Uid::effective().is_root() {
        let mut c = Command::new("pacman");
        c.arg(pacman_flag);
        c
    } else {
        let mut c = crate::config::sudo_cmd();
        c.args(["pacman", pacman_flag]);
        c
    };

    let status = cmd
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .status()
        .with_context(|| format!("Failed to execute pacman {}", pacman_flag))?;

    if !status.success() {
        eprintln!(
            "shin: pacman {} reported errors (likely broken partial downloads), shin cache already cleaned",
            pacman_flag
        );
        let _ = log_event(
            "CLEAN",
            &format!(
                "Cleared ~/.cache/shin/build/*; pacman {} reported errors",
                pacman_flag
            ),
        );
        return Ok(());
    }

    let _ = log_event(
        "CLEAN",
        &format!("Cleared ~/.cache/shin/build/* and ran pacman {}", pacman_flag),
    );
    Ok(())
}

fn clean_partial_pacman_downloads() {
    let pkg_cache = Path::new("/var/cache/pacman/pkg");
    let Ok(entries) = fs::read_dir(pkg_cache) else {
        return;
    };

    let mut partials: Vec<PathBuf> = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
            if name.starts_with("download-") {
                partials.push(path);
            }
        }
    }

    if partials.is_empty() {
        return;
    }

    println!(
        "shin: removing {} partial download entry(s) from /var/cache/pacman/pkg...",
        partials.len()
    );

    if Uid::effective().is_root() {
        for path in &partials {
            if path.is_dir() {
                let _ = fs::remove_dir_all(path);
            } else {
                let _ = fs::remove_file(path);
            }
        }
    } else {
        let mut cmd = crate::config::sudo_cmd();
        cmd.args(["rm", "-rf"]);
        for path in &partials {
            cmd.arg(path);
        }
        let _ = cmd
            .stdin(Stdio::inherit())
            .stdout(Stdio::inherit())
            .stderr(Stdio::inherit())
            .status();
    }
}

fn clear_shin_build_cache() -> Result<()> {
    let home = env::var("HOME").context("HOME environment variable is not set")?;
    let build_root = PathBuf::from(home).join(".cache").join("shin").join("build");

    if !build_root.exists() {
        println!("shin: ~/.cache/shin/build is already empty.");
        return Ok(());
    }

    let mut removed = 0usize;
    for entry in fs::read_dir(&build_root)
        .with_context(|| format!("Failed to read {}", build_root.display()))?
    {
        let entry = entry?;
        let path = entry.path();
        if path.is_dir() {
            fs::remove_dir_all(&path)
                .with_context(|| format!("Failed to remove directory {}", path.display()))?;
        } else {
            fs::remove_file(&path)
                .with_context(|| format!("Failed to remove file {}", path.display()))?;
        }
        removed += 1;
    }

    println!(
        "shin: removed {} cached build item(s) from {}",
        removed,
        build_root.display()
    );
    Ok(())
}
