use crate::config::log_event;
use crate::search::{compare_versions, PackageCandidate, RepoSource};
use alpm::{Alpm, DepMod};
use anyhow::{bail, Result};
use std::cmp::Ordering;
use std::io::{self, Write};

#[derive(Debug, Clone)]
pub struct ConflictDetail {
    pub target_pkg: String,
    pub required_dep: String,
    pub installed_dep: String,
    pub required_by: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConflictResolution {
    KeepExisting,
    Replace,
    Skip,
    Abort,
}

#[derive(Debug, Clone)]
pub struct InstallPlan {
    pub binary_targets: Vec<PackageCandidate>,
    pub aur_targets: Vec<PackageCandidate>,
    pub skipped_targets: Vec<String>,
}

pub fn build_install_plan(
    handle: &Alpm,
    candidates: &[PackageCandidate],
) -> Result<InstallPlan> {
    let localdb = handle.localdb();
    let mut binary_targets = Vec::new();
    let mut aur_targets = Vec::new();
    let mut skipped_targets = Vec::new();

    for cand in candidates {
        if let Ok(local_pkg) = localdb.pkg(cand.name.as_str()) {
            let cmp = compare_versions(cand.version.as_str(), local_pkg.version().as_str());
            if cmp != Ordering::Greater {
                println!(
                    "shin: {} ({}) is already installed and up to date, skipping.",
                    cand.name,
                    local_pkg.version().as_str()
                );
                skipped_targets.push(cand.name.clone());
                continue;
            }
        }

        if let Some(conflict) = detect_candidate_conflict(handle, cand) {
            match prompt_conflict_resolution(&conflict)? {
                ConflictResolution::KeepExisting | ConflictResolution::Skip => {
                    skipped_targets.push(cand.name.clone());
                    continue;
                }
                ConflictResolution::Replace => {}
                ConflictResolution::Abort => {
                    bail!("Installation aborted due to conflict on '{}'.", cand.name);
                }
            }
        }

        if cand.source == RepoSource::Aur {
            aur_targets.push(cand.clone());
        } else {
            binary_targets.push(cand.clone());
        }
    }

    Ok(InstallPlan {
        binary_targets,
        aur_targets,
        skipped_targets,
    })
}

/// Find an installed package by name OR by `provides=()`.
/// Returns (package, provided_version_if_via_provides).
/// `None` in the version slot means either a direct package match (use package
/// version) or a provides without a declared version (unverifiable — defer to pacman).
fn find_provider<'a>(
    localdb: &'a alpm::Db,
    name: &str,
) -> Option<(&'a alpm::Package, Option<String>)> {
    if let Ok(p) = localdb.pkg(name) {
        return Some((p, None));
    }
    for p in localdb.pkgs() {
        for prov in p.provides() {
            if prov.name() == name {
                let v = prov.version().map(|v| v.as_str().to_string());
                return Some((p, v));
            }
        }
    }
    None
}

fn detect_candidate_conflict(handle: &Alpm, cand: &PackageCandidate) -> Option<ConflictDetail> {
    let localdb = handle.localdb();

    let mut sync_pkg_found = None;
    for db in handle.syncdbs() {
        if db.name() == cand.repo_name {
            if let Ok(p) = db.pkg(cand.name.as_str()) {
                sync_pkg_found = Some(p);
                break;
            }
        }
    }

    let sync_pkg = sync_pkg_found?;

    for conf in sync_pkg.conflicts() {
        let conf_name = conf.name();
        if conf_name == cand.name {
            continue;
        }
        if let Some((installed, _)) = find_provider(localdb, conf_name) {
            let required_by: Vec<String> = installed
                .required_by()
                .iter()
                .map(|s| s.to_string())
                .collect();
            return Some(ConflictDetail {
                target_pkg: cand.name.clone(),
                required_dep: format!("{} (conflicts with {})", cand.name, conf_name),
                installed_dep: format!("{}-{}", installed.name(), installed.version().as_str()),
                required_by,
            });
        }
    }

    for dep in sync_pkg.depends() {
        let dep_name = dep.name();
        if let Some((installed, provided_ver)) = find_provider(localdb, dep_name) {
            // For soname deps (e.g. `libpcap.so=1-64`) compare against the
            // version the provider DECLARES in provides=(), not the provider's
            // own package version. Direct name matches use package version;
            // unversioned provides defer to pacman at install time.
            let inst_ver: &str = match provided_ver {
                Some(ref v) => v.as_str(),
                None if installed.name() == dep_name => installed.version().as_str(),
                None => continue,
            };
            let violated = match (dep.depmod(), dep.version()) {
                (DepMod::Eq, Some(req_v)) => compare_versions(inst_ver, req_v.as_str()) != Ordering::Equal,
                (DepMod::Ge, Some(req_v)) => compare_versions(inst_ver, req_v.as_str()) == Ordering::Less,
                (DepMod::Le, Some(req_v)) => compare_versions(inst_ver, req_v.as_str()) == Ordering::Greater,
                (DepMod::Gt, Some(req_v)) => compare_versions(inst_ver, req_v.as_str()) != Ordering::Greater,
                (DepMod::Lt, Some(req_v)) => compare_versions(inst_ver, req_v.as_str()) != Ordering::Less,
                _ => false,
            };

            if violated {
                let req_ver_str = dep.version().map(|v| v.as_str()).unwrap_or("");
                let required_by: Vec<String> = installed
                    .required_by()
                    .iter()
                    .map(|s| s.to_string())
                    .collect();
                return Some(ConflictDetail {
                    target_pkg: cand.name.clone(),
                    required_dep: format!("{}{}", dep_name, req_ver_str),
                    installed_dep: format!("{}-{}", installed.name(), inst_ver),
                    required_by,
                });
            }
        }
    }

    None
}

pub fn prompt_conflict_resolution(conflict: &ConflictDetail) -> Result<ConflictResolution> {
    println!(
        "\nConflict: {} ({}) vs installed {}.",
        conflict.target_pkg, conflict.required_dep, conflict.installed_dep
    );
    if !conflict.required_by.is_empty() {
        println!(
            "  {} is needed by: {}",
            conflict.installed_dep,
            conflict.required_by.join(", ")
        );
    }
    print!("[1] Keep existing [2] Replace [3] Skip [4] Abort (default): ");
    io::stdout().flush()?;

    let mut input = String::new();
    io::stdin().read_line(&mut input)?;
    let choice = match input.trim() {
        "1" => ConflictResolution::KeepExisting,
        "2" => ConflictResolution::Replace,
        "3" => ConflictResolution::Skip,
        "" | "4" => ConflictResolution::Abort,
        _ => ConflictResolution::Abort,
    };

    let _ = log_event(
        "CONFLICT",
        &format!(
            "Target '{}' ({}) vs '{}': user selected {:?}",
            conflict.target_pkg, conflict.required_dep, conflict.installed_dep, choice
        ),
    );

    Ok(choice)
}
