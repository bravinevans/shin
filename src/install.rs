use crate::config::log_event;
use crate::resolve::InstallPlan;
use crate::trust::review_aur_pkgbuild;
use anyhow::{bail, Context, Result};
use nix::unistd::Uid;
use std::fs;
use std::path::PathBuf;
use std::process::{Command, Stdio};

pub fn aur_build_dir(pkg_name: &str) -> Result<PathBuf> {
    // Defensive: reject names that could escape the cache directory.
    if pkg_name.is_empty()
        || pkg_name == "."
        || pkg_name == ".."
        || pkg_name.starts_with('.')
        || pkg_name.contains('/')
        || pkg_name.contains('\\')
    {
        bail!("Invalid AUR package name: {:?}", pkg_name);
    }
    let home = crate::config::home_dir()?;
    let dir = PathBuf::from(home)
        .join(".cache")
        .join("shin")
        .join("build")
        .join(pkg_name);
    fs::create_dir_all(&dir)
        .with_context(|| format!("Failed to create build directory {}", dir.display()))?;
    Ok(dir)
}

pub fn install_binary_packages(pkgs: &[String]) -> Result<()> {
    if pkgs.is_empty() {
        return Ok(());
    }

    let mut cmd = if Uid::effective().is_root() {
        let mut c = Command::new("pacman");
        c.arg("-S").args(pkgs);
        c
    } else {
        let mut c = crate::config::sudo_cmd();
        c.arg("pacman").arg("-S").args(pkgs);
        c
    };

    let status = cmd
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .status()
        .context("Failed to execute pacman -S")?;

    if !status.success() {
        use std::os::unix::process::ExitStatusExt;
        // SIGINT (Ctrl-C) is not a failure — the user interrupted intentionally.
        if status.signal() == Some(2) {
            let _ = log_event(
                "INSTALL",
                &format!("User interrupted pacman -S for: {}", pkgs.join(", ")),
            );
            return Ok(());
        }
        let code = status.code().unwrap_or(-1);
        bail!(
            "pacman -S exited {} for packages: {}. This is expected if you declined the install prompt; check the output above.",
            code,
            pkgs.join(", ")
        );
    }

    let _ = log_event("INSTALL", &format!("Installed binary packages: {}", pkgs.join(", ")));
    Ok(())
}

pub fn build_and_install_aur(pkg_name: &str, skip_review: bool) -> Result<()> {
    if Uid::effective().is_root() {
        bail!("Refusing to build AUR package '{}' as root. Run shin as a normal user.", pkg_name);
    }

    let build_dir = aur_build_dir(pkg_name)?;
    let git_dir = build_dir.join(".git");
    let pkgbuild_path = build_dir.join("PKGBUILD");
    let repo_url = format!("https://aur.archlinux.org/{}.git", pkg_name);

    // Snapshot old PKGBUILD before pull/clone for diff display.
    let old_pkgbuild = fs::read_to_string(&pkgbuild_path).ok();

    if git_dir.exists() {
        println!("shin: updating cached AUR repo in {}...", build_dir.display());
        let status = Command::new("git")
            .args(["pull", "--ff-only"])
            .current_dir(&build_dir)
            .stdin(Stdio::inherit())
            .stdout(Stdio::inherit())
            .stderr(Stdio::inherit())
            .status()
            .context("Failed to execute git pull for AUR repository")?;
        if !status.success() {
            bail!("git pull failed for AUR package '{}'", pkg_name);
        }
    } else {
        if build_dir.exists() {
            fs::remove_dir_all(&build_dir)?;
        }
        println!("shin: cloning {} into {}...", repo_url, build_dir.display());
        let status = Command::new("git")
            .args(["clone", &repo_url])
            .arg(&build_dir)
            .stdin(Stdio::inherit())
            .stdout(Stdio::inherit())
            .stderr(Stdio::inherit())
            .status()
            .context("Failed to execute git clone for AUR repository")?;
        if !status.success() {
            bail!("git clone failed for AUR package '{}'", pkg_name);
        }
    }

    // Review the LOCAL PKGBUILD makepkg will execute — kills the cgit/clone TOCTOU.
    if !skip_review {
        let local_pkgbuild = fs::read_to_string(&pkgbuild_path).with_context(|| {
            format!("Failed to read local PKGBUILD at {}", pkgbuild_path.display())
        })?;
        let cached_for_diff = old_pkgbuild.as_deref().unwrap_or("");
        if !review_aur_pkgbuild(pkg_name, &local_pkgbuild, Some(cached_for_diff))? {
            println!("Aborted: PKGBUILD review rejected for '{}'.", pkg_name);
            return Ok(());
        }
    }

    println!("shin: building and installing '{}' with makepkg -si...", pkg_name);
    let status = Command::new("makepkg")
        .args(["-si"])
        .current_dir(&build_dir)
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .status()
        .context("Failed to execute makepkg -si")?;

    if !status.success() {
        bail!("makepkg -si failed for AUR package '{}'", pkg_name);
    }

    let _ = log_event("INSTALL_AUR", &format!("Built and installed AUR package '{}'", pkg_name));
    Ok(())
}

pub fn execute_install_plan(plan: &InstallPlan) -> Result<()> {
    if plan.binary_targets.is_empty() && plan.aur_targets.is_empty() && plan.skipped_targets.is_empty() {
        return Ok(());
    }

    if !plan.binary_targets.is_empty() {
        let bin_names: Vec<String> = plan
            .binary_targets
            .iter()
            .map(|c| format!("{}/{}", c.repo_name, c.name))
            .collect();
        install_binary_packages(&bin_names)?;
    }

    for aur_pkg in &plan.aur_targets {
        build_and_install_aur(&aur_pkg.name, false)?;
    }

    Ok(())
}

pub fn remove_package(pkg_name: &str) -> Result<()> {
    let mut cmd = if Uid::effective().is_root() {
        let mut c = Command::new("pacman");
        c.args(["-Rns", pkg_name]);
        c
    } else {
        let mut c = crate::config::sudo_cmd();
        c.args(["pacman", "-Rns", pkg_name]);
        c
    };

    let status = cmd
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .status()
        .context("Failed to execute pacman -Rns")?;

    if !status.success() {
        bail!("pacman -Rns failed for '{}'", pkg_name);
    }

    let _ = log_event("REMOVE", &format!("Removed package '{}'", pkg_name));
    Ok(())
}
