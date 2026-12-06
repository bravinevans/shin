mod aur_upgrade;
mod clean;
mod config;
mod install;
mod resolve;
mod search;
mod sync;
mod trust;

use alpm::Alpm;
use anyhow::{bail, Context, Result};
use clap::Parser;
use std::path::Path;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Parser, Debug)]
#[command(
    name = "shin",
    version = VERSION,
    about = "Unified Arch, BlackArch, Chaotic-AUR, and AUR package manager helper",
    override_usage = "shin [OPTIONS] [PKG]"
)]
struct Cli {
    /// Sync / install package (combine with -s, -y/-u, -b, --chaotic, -a, -c/-cc)
    #[arg(short = 'S', action = clap::ArgAction::Count)]
    sync_flag: u8,

    /// Search repositories (used as -Ss <pkg>)
    #[arg(short = 's', long = "search")]
    search: bool,

    /// Refresh all databases (used in -Syu)
    #[arg(short = 'y', long = "refresh")]
    refresh: bool,

    /// Upgrade all installed packages (used in -Syu)
    #[arg(short = 'u', long = "sysupgrade")]
    sysupgrade: bool,

    /// Force BlackArch repository only (used as -Sb <pkg>)
    #[arg(short = 'b', long = "blackarch")]
    blackarch: bool,

    /// Force Chaotic-AUR repository only (used as -S --chaotic <pkg>)
    #[arg(long = "chaotic")]
    chaotic: bool,

    /// Clean build and pacman caches (-Sc for clean, -Scc for deep clean)
    #[arg(short = 'c', long = "clean", action = clap::ArgAction::Count)]
    clean: u8,

    /// Force AUR only (used as -Sa <pkg>, or with -Syu --aur for AUR upgrades)
    #[arg(short = 'a', long = "aur")]
    aur: bool,

    /// Remove package (used as -R <pkg>)
    #[arg(short = 'R', long = "remove")]
    remove: bool,

    /// Target package name or search query
    pkg: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    Install { pkg: String, target: RepoTarget },
    Search { query: String },
    SysUpgrade { aur: bool },
    Remove { pkg: String },
    Clean { deep: bool },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RepoTarget {
    Auto,
    BlackArch,
    ChaoticAur,
    Aur,
}

pub fn parse_cli() -> Result<Command> {
    let cli = Cli::parse();

    if cli.remove {
        if cli.sync_flag > 0
            || cli.search
            || cli.refresh
            || cli.sysupgrade
            || cli.blackarch
            || cli.chaotic
            || cli.clean > 0
            || cli.aur
        {
            bail!("Invalid flag combination with -R");
        }
        let pkg = cli.pkg.context("Missing package name for -R <pkg>")?;
        return Ok(Command::Remove { pkg });
    }

    if cli.sync_flag == 0 {
        bail!("Invalid command. Supported: -S <pkg>, -Ss <pkg>, -Syu, -Syu --aur, -Sb <pkg>, -S --chaotic <pkg>, -Sa <pkg>, -R <pkg>, -Sc, -Scc");
    }

    if cli.search {
        if cli.refresh || cli.sysupgrade || cli.blackarch || cli.chaotic || cli.clean > 0 || cli.aur {
            bail!("Invalid flag combination with -Ss");
        }
        let query = cli.pkg.context("Missing search query for -Ss <pkg>")?;
        return Ok(Command::Search { query });
    }

    if cli.refresh || cli.sysupgrade {
        if !(cli.refresh && cli.sysupgrade)
            || cli.blackarch
            || cli.chaotic
            || cli.clean > 0
            || cli.pkg.is_some()
        {
            bail!("Use exact flag `shin -Syu` or `shin -Syu --aur` for full sync and upgrade");
        }
        return Ok(Command::SysUpgrade { aur: cli.aur });
    }

    if cli.clean > 0 {
        if cli.clean > 2 || cli.search || cli.refresh || cli.sysupgrade || cli.blackarch || cli.chaotic || cli.aur {
            bail!("Invalid flag combination with -Sc / -Scc");
        }
        if cli.pkg.is_some() {
            bail!("`-Sc` and `-Scc` are strictly for cache cleaning. Use `shin -S --chaotic <pkg>` to install from Chaotic-AUR.");
        }
        return Ok(Command::Clean {
            deep: cli.clean >= 2,
        });
    }

    let mode_count = u8::from(cli.blackarch) + u8::from(cli.chaotic) + u8::from(cli.aur);
    if mode_count > 1 {
        bail!("Cannot combine -b, --chaotic, and -a flags");
    }

    let target = if cli.blackarch {
        RepoTarget::BlackArch
    } else if cli.chaotic {
        RepoTarget::ChaoticAur
    } else if cli.aur {
        RepoTarget::Aur
    } else {
        RepoTarget::Auto
    };

    let pkg = cli.pkg.context("Missing package name")?;
    Ok(Command::Install { pkg, target })
}

fn init_alpm(cfg: &config::ShinConfig) -> Result<Alpm> {
    let handle = Alpm::new(crate::config::pacman_root(), crate::config::pacman_dbpath())
        .context("Failed to initialize libalpm handle")?;
    for repo in &cfg.enabled_repos {
        if repo != "aur" {
            let _ = handle.register_syncdb(repo.as_str(), alpm::SigLevel::USE_DEFAULT);
        }
    }
    Ok(handle)
}

#[tokio::main]
async fn main() -> Result<()> {
    let cmd = parse_cli()?;
    let mut cfg = config::ShinConfig::load()?;

    match cmd {
        Command::Search { query } => {
            let target_repos: Vec<&str> = cfg
                .enabled_repos
                .iter()
                .filter(|r| r.as_str() != "aur")
                .map(String::as_str)
                .collect();
            sync::lazy_sync_for_target(&target_repos, &cfg)?;

            let handle = init_alpm(&cfg)?;
            let candidates = search::resolve_candidates(&handle, &query, RepoTarget::Auto, false).await?;
            if candidates.is_empty() {
                println!("No matches found for '{}'", query);
            } else {
                for c in candidates {
                    println!("{}/{} {}\n    {}", c.repo_name, c.name, c.version, c.description);
                }
            }
            Ok(())
        }
        Command::Install { pkg, target } => {
            match target {
                RepoTarget::BlackArch => {
                    if !cfg.ensure_blackarch_enabled()? {
                        println!("Aborted: BlackArch repository was not enabled.");
                        return Ok(());
                    }
                    sync::lazy_sync_for_target(&["blackarch"], &cfg)?;
                }
                RepoTarget::ChaoticAur => {
                    if !cfg.ensure_chaotic_enabled()? {
                        println!("Aborted: Chaotic-AUR repository was not enabled.");
                        return Ok(());
                    }
                    sync::lazy_sync_for_target(&["chaotic-aur"], &cfg)?;
                }
                RepoTarget::Aur => {}
                RepoTarget::Auto => {
                    let target_repos: Vec<&str> = cfg
                        .enabled_repos
                        .iter()
                        .filter(|r| r.as_str() != "aur")
                        .map(String::as_str)
                        .collect();
                    sync::lazy_sync_for_target(&target_repos, &cfg)?;
                }
            }

            let handle = init_alpm(&cfg)?;
            let candidates = search::resolve_candidates(&handle, &pkg, target, true).await?;
            let chosen = candidates
                .into_iter()
                .next()
                .with_context(|| {
                    format!(
                        "Package '{}' not found in the requested repositories. \
                         Try `shin -Ss {}` to search across all enabled repositories.",
                        pkg, pkg
                    )
                })?;

            // AUR PKGBUILD review runs inside build_and_install_aur against the
            // local clone (kills the cgit/clone TOCTOU). Binary repos need only
            // the keyring check here.
            if chosen.source != search::RepoSource::Aur {
                let cache_pkg_path = Path::new("/var/cache/pacman/pkg");
                trust::verify_binary_signature(&chosen.repo_name, cache_pkg_path)?;
            }

            let plan = resolve::build_install_plan(&handle, &[chosen])?;
            install::execute_install_plan(&plan)?;
            Ok(())
        }
        Command::SysUpgrade { aur } => {
            sync::full_sync_all(&cfg)?;
            if aur {
                let handle = init_alpm(&cfg)?;
                aur_upgrade::run_aur_upgrade(&handle).await?;
            }
            Ok(())
        }
        Command::Remove { pkg } => {
            install::remove_package(&pkg)?;
            Ok(())
        }
        Command::Clean { deep } => {
            clean::clean_caches(deep)?;
            Ok(())
        }
    }
}
