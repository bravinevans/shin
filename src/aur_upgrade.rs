use crate::config::log_event;
use crate::install::build_and_install_aur;
use crate::search::{compare_versions, search_aur_rpc};
use alpm::Alpm;
use anyhow::Result;
use std::cmp::Ordering;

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
        println!(
            "shin: upgrading AUR package '{}' ({} -> {})",
            pkg, old_ver, new_ver
        );
        // build_and_install_aur reviews the LOCAL PKGBUILD (post clone/pull)
        // and audits it, eliminating the cgit-vs-clone TOCTOU race.
        build_and_install_aur(&pkg, false)?;
        let _ = log_event(
            "AUR_UPGRADE",
            &format!("Upgrade workflow completed for '{}' ({} -> {})", pkg, old_ver, new_ver),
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

