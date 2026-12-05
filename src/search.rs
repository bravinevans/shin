use crate::RepoTarget;
use alpm::Alpm;
use anyhow::{Context, Result};
use serde::Deserialize;
use std::cmp::Ordering;
use std::collections::HashMap;

pub const AUR_RPC_URL: &str = "https://aur.archlinux.org/rpc/";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum RepoSource {
    Arch = 1,
    ChaoticAur = 2,
    BlackArch = 3,
    Aur = 4,
}

#[derive(Debug, Clone)]
pub struct PackageCandidate {
    pub name: String,
    pub version: String,
    pub repo_name: String,
    pub source: RepoSource,
    pub description: String,
}

#[derive(Debug, Deserialize)]
struct AurRpcResponse {
    results: Vec<AurPackage>,
}

#[derive(Debug, Deserialize)]
struct AurPackage {
    #[serde(rename = "Name")]
    name: String,
    #[serde(rename = "Version")]
    version: String,
    #[serde(rename = "Description")]
    description: Option<String>,
}

pub fn compare_versions(ver_a: &str, ver_b: &str) -> Ordering {
    alpm::vercmp(ver_a, ver_b)
}

fn map_db_to_source(db_name: &str) -> RepoSource {
    match db_name {
        "core" | "extra" | "multilib" => RepoSource::Arch,
        "chaotic-aur" => RepoSource::ChaoticAur,
        "blackarch" => RepoSource::BlackArch,
        _ => RepoSource::Arch,
    }
}

pub fn search_alpm_dbs(handle: &Alpm, query: &str, exact: bool) -> Result<Vec<PackageCandidate>> {
    let q_lower = query.to_lowercase();
    let mut results = Vec::new();

    for db in handle.syncdbs() {
        let db_name = db.name().to_string();
        let source = map_db_to_source(&db_name);

        if exact {
            if let Ok(pkg) = db.pkg(query) {
                results.push(PackageCandidate {
                    name: pkg.name().to_string(),
                    version: pkg.version().as_str().to_string(),
                    repo_name: db_name,
                    source,
                    description: pkg.desc().unwrap_or("").to_string(),
                });
            }
        } else {
            for pkg in db.pkgs() {
                let name = pkg.name();
                let desc = pkg.desc().unwrap_or("");
                if name.to_lowercase().contains(&q_lower) || desc.to_lowercase().contains(&q_lower) {
                    results.push(PackageCandidate {
                        name: name.to_string(),
                        version: pkg.version().as_str().to_string(),
                        repo_name: db_name.clone(),
                        source,
                        description: desc.to_string(),
                    });
                }
            }
        }
    }

    Ok(results)
}

pub async fn search_aur_rpc(query: &str, exact: bool) -> Result<Vec<PackageCandidate>> {
    let client = reqwest::Client::builder()
        .user_agent(concat!("shin/", env!("CARGO_PKG_VERSION")))
        .build()
        .context("Failed to build HTTP client for AUR RPC")?;

    let req_type = if exact { "info" } else { "search" };
    let resp = client
        .get(AUR_RPC_URL)
        .query(&[("v", "5"), ("type", req_type), ("arg", query)])
        .send()
        .await
        .context("Failed to query AUR RPC API")?
        .error_for_status()
        .context("AUR RPC API returned HTTP error status")?;

    let parsed: AurRpcResponse = resp
        .json()
        .await
        .context("Failed to parse AUR RPC JSON response")?;

    let mut out = Vec::new();
    for pkg in parsed.results {
        if exact && pkg.name != query {
            continue;
        }
        out.push(PackageCandidate {
            name: pkg.name,
            version: pkg.version,
            repo_name: "aur".to_string(),
            source: RepoSource::Aur,
            description: pkg.description.unwrap_or_default(),
        });
    }

    Ok(out)
}

fn matches_target(candidate: &PackageCandidate, target: RepoTarget) -> bool {
    match target {
        RepoTarget::Auto => true,
        RepoTarget::BlackArch => candidate.source == RepoSource::BlackArch,
        RepoTarget::ChaoticAur => candidate.source == RepoSource::ChaoticAur,
        RepoTarget::Aur => candidate.source == RepoSource::Aur,
    }
}

pub async fn resolve_candidates(
    handle: &Alpm,
    query: &str,
    target: RepoTarget,
    exact: bool,
) -> Result<Vec<PackageCandidate>> {
    let (alpm_res, aur_res) = tokio::join!(
        async { search_alpm_dbs(handle, query, exact) },
        search_aur_rpc(query, exact)
    );

    let mut all = alpm_res?;
    match aur_res {
        Ok(aur_pkgs) => all.extend(aur_pkgs),
        Err(e) if target == RepoTarget::Aur => return Err(e),
        Err(_) => {}
    }

    let mut deduped: HashMap<String, PackageCandidate> = HashMap::new();
    for cand in all {
        if !matches_target(&cand, target) {
            continue;
        }

        match deduped.get(&cand.name) {
            None => {
                deduped.insert(cand.name.clone(), cand);
            }
            Some(existing) => {
                let replace = if cand.source != existing.source {
                    cand.source < existing.source
                } else {
                    compare_versions(&cand.version, &existing.version) == Ordering::Greater
                };
                if replace {
                    deduped.insert(cand.name.clone(), cand);
                }
            }
        }
    }

    let mut final_list: Vec<PackageCandidate> = deduped.into_values().collect();
    final_list.sort_by(|a, b| a.source.cmp(&b.source).then_with(|| a.name.cmp(&b.name)));
    Ok(final_list)
}
