use crate::config::log_event;
use crate::install::build_and_install_aur;
use crate::search::{compare_versions, search_aur_rpc};
use crate::trust::audit_pkgbuild;
use alpm::Alpm;
use anyhow::{Context, Result};
use std::cmp::Ordering;
use std::env;
use std::fs;
use std::io::{self, Write};
use std::path::PathBuf;

pub fn get_aur_installed_packages(handle: &Alpm) -> Vec<(String, String)> {
    let localdb = handle.localdb();
    let syncdbs = handle.syncdbs();
    let mut aur_pkgs = Vec::new();

    for pkg in localdb.pkgs() {
        let name = pkg.name();
        let in_sync = syncdbs.iter().any(|db| db.pkg(name).is_ok());
        if !in_sync {
            aur_pkgs.push((name.to_string(), pkg.version().as_str().to_string()));
        }
    }

    aur_pkgs.sort_by(|a, b| a.0.cmp(&b.0));
    aur_pkgs
}

pub async fn check_aur_updates(
    installed: Vec<(String, String)>,
) -> Result<Vec<(String, String, String)>> {
    let mut updates = Vec::new();

    for (name, old_ver) in installed {
        let matches = match search_aur_rpc(&name, true).await {
            Ok(res) => res,
            Err(_) => continue,
        };

        if let Some(aur_pkg) = matches.into_iter().find(|p| p.name == name) {
            if compare_versions(&aur_pkg.version, &old_ver) == Ordering::Greater {
                updates.push((name, old_ver, aur_pkg.version));
            }
        }
    }

    Ok(updates)
}

pub async fn upgrade_aur_packages(updates: Vec<(String, String, String)>) -> Result<()> {
    if updates.is_empty() {
        println!("shin: all AUR packages are up to date.");
        return Ok(());
    }

    println!("shin: {} AUR update(s) available:", updates.len());
    for (pkg, old_ver, new_ver) in &updates {
        println!("  {} {} -> {}", pkg, old_ver, new_ver);
    }

    for (pkg, old_ver, new_ver) in updates {
        let old_pkgbuild = read_cached_pkgbuild(&pkg);
        let new_pkgbuild = fetch_aur_pkgbuild(&pkg).await?;

        println!("============================================================");
        if let Some(ref old_content) = old_pkgbuild {
            println!("shin: PKGBUILD DIFF for '{}' ({} -> {})", pkg, old_ver, new_ver);
            println!("============================================================");
            print_diff(old_content, &new_pkgbuild);
        } else {
            println!("shin: FULL PKGBUILD for '{}' ({} -> {})", pkg, old_ver, new_ver);
            println!("============================================================");
            println!("{}", new_pkgbuild);
        }
        println!("============================================================");

        let findings = audit_pkgbuild(&new_pkgbuild);
        if !findings.is_empty() {
            println!("WARNING: Suspicious patterns detected in PKGBUILD for '{}':", pkg);
            for f in &findings {
                println!("  [{}] {}", f.severity, f.message);
            }
            println!("============================================================");
        }

        let prompt = format!("AUR upgrade: {} {} -> {}. Continue? [y/N] ", pkg, old_ver, new_ver);
        if !prompt_yes_no_default_no(&prompt)? {
            println!("shin: skipped AUR upgrade for '{}'.", pkg);
            let _ = log_event(
                "AUR_UPGRADE_SKIP",
                &format!("Skipped AUR upgrade '{}' ({} -> {})", pkg, old_ver, new_ver),
            );
            continue;
        }

        build_and_install_aur(&pkg, true)?;
        let _ = log_event(
            "AUR_UPGRADE",
            &format!("Upgraded AUR package '{}' ({} -> {})", pkg, old_ver, new_ver),
        );
    }

    Ok(())
}

pub async fn run_aur_upgrade(handle: &Alpm) -> Result<()> {
    println!("shin: checking AUR packages for updates...");
    let installed = get_aur_installed_packages(handle);
    if installed.is_empty() {
        println!("shin: no foreign/AUR packages installed.");
        return Ok(());
    }

    let updates = check_aur_updates(installed).await?;
    upgrade_aur_packages(updates).await
}

fn read_cached_pkgbuild(pkg_name: &str) -> Option<String> {
    let home = env::var("HOME").ok()?;
    let path = PathBuf::from(home)
        .join(".cache")
        .join("shin")
        .join("build")
        .join(pkg_name)
        .join("PKGBUILD");
    fs::read_to_string(path).ok()
}

async fn fetch_aur_pkgbuild(pkg_name: &str) -> Result<String> {
    let url = format!(
        "https://aur.archlinux.org/cgit/aur.git/plain/PKGBUILD?h={}",
        pkg_name
    );
    let client = reqwest::Client::builder()
        .user_agent("shin/1.1.1")
        .build()
        .context("Failed to create HTTP client for PKGBUILD fetch")?;
    let resp = client
        .get(&url)
        .send()
        .await
        .with_context(|| format!("Failed to fetch PKGBUILD from {}", url))?
        .error_for_status()
        .with_context(|| format!("AUR returned error fetching PKGBUILD for '{}'", pkg_name))?;
    resp.text()
        .await
        .context("Failed to decode PKGBUILD response body")
}

fn print_diff(old: &str, new: &str) {
    let old_lines: Vec<&str> = old.lines().collect();
    let new_lines: Vec<&str> = new.lines().collect();

    if old_lines == new_lines {
        println!("(No changes in PKGBUILD since cached build)");
        return;
    }

    for line in &old_lines {
        if !new_lines.contains(line) {
            println!("- {}", line);
        }
    }
    for line in &new_lines {
        if !old_lines.contains(line) {
            println!("+ {}", line);
        }
    }
}

fn prompt_yes_no_default_no(prompt: &str) -> Result<bool> {
    print!("{}", prompt);
    io::stdout().flush()?;
    let mut input = String::new();
    io::stdin().read_line(&mut input)?;
    let trimmed = input.trim();
    Ok(trimmed.eq_ignore_ascii_case("y") || trimmed.eq_ignore_ascii_case("yes"))
}
