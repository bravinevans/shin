# shin

A unified, security-first Linux package manager helper written in Rust on top of `libalpm`.  
Install, search, upgrade, and clean packages across **Arch Linux** (`core`, `extra`, `multilib`), **Chaotic-AUR**, **BlackArch**, and the **AUR** from a single command — without needing to know which repository hosts a package.

---

## Architecture Pipeline

```mermaid
flowchart TD
    A[CLI: shin -S / -Ss / -Syu / -Sb / --chaotic / -Sa / -R / -Sc / -Scc] --> B[Config Manager<br/>/etc/shin.conf + /etc/pacman.conf]
    B --> C{Target Flag?}
    C -->|-Sb / --chaotic| D[Repo Auto-Enable<br/>Prompt once & write pacman.conf]
    C -->|-S / -Ss| E[Lazy Per-Repo Sync<br/>Check mtime < 6h TTL]
    C -->|-Syu / --aur| F[Full System Sync<br/>pacman -Syu + Optional AUR Diff]
    D --> E
    E --> G[Parallel Search Engine<br/>libalpm DBs + AUR RPC v5]
    G --> H[Deduplicate & Rank<br/>Explicit Flag > Arch > Chaotic > BlackArch > AUR<br/>Version Compare via alpm::vercmp]
    H --> I{Trust & Security Gate}
    I -->|Binary| J[GPG Signature & Keyring Check<br/>Prompt before pacman-key import]
    I -->|AUR| K[Static PKGBUILD Audit + Full/Diff Review<br/>Mandatory y/N prompt, default N]
    J --> L[Dependency & Conflict Graph<br/>libalpm localdb + SMART ASK]
    K --> L
    L -->|Binary| M[sudo pacman -S<br/>Interactive, no --force/--noconfirm]
    L -->|AUR| N[Non-Root Build in ~/.cache/shin/build/<pkg><br/>git clone + makepkg -si]
    M --> O[Audit Log: /var/log/shin.log]
    N --> O
```

---

## Repository Structure

```text
shin/
├── .github/
│   └── workflows/
│       ├── ci.yml          # Arch Linux CI workflow (cargo check, clippy -D warnings, cargo test, safety audit)
│       └── release.yml     # Automated Arch .pkg.tar.zst build & GitHub Release on v* tags
├── Cargo.toml              # Rust dependencies (alpm, tokio, reqwest, clap, nix, serde, toml)
├── Cargo.lock              # Locked dependency graph for reproducible builds
├── LICENSE                 # MIT License
├── README.md               # Setup guide, architecture diagram, and CLI reference
├── REPORT.md               # Engineering report: architecture, issues encountered, and fixes
├── packaging/
│   └── PKGBUILD            # AUR-ready Arch Linux package definition
└── src/
    ├── main.rs             # CLI flag parser (clap) and command dispatcher
    ├── config.rs           # /etc/shin.conf state, /etc/pacman.conf auto-enable, /var/log/shin.log
    ├── sync.rs             # Lazy per-repo sync (6-hour mtime TTL) and -Syu full sync
    ├── search.rs           # Parallel libalpm + AUR RPC v5 search, deduplication, alpm::vercmp
    ├── trust.rs            # GPG signature verification, key import prompt, PKGBUILD static audit
    ├── resolve.rs          # libalpm conflict inspection and SMART ASK interactive prompt
    ├── install.rs          # Interactive pacman wrapper and non-root ~/.cache/shin/build makepkg
    ├── aur_upgrade.rs      # Foreign package detector and per-package AUR diff upgrade flow
    └── clean.rs            # Build cache cleaner, partial download sweeper, and pacman -Sc/-Scc
```

---

## Setup & Installation Guide

### Option 1: Install Prebuilt Arch Package (Fastest)
Install the signed/checksummed `x86_64` release directly via `pacman`:
```bash
sudo pacman -U [https://github.com/bravinevans/shin/releases/download/v1.1.3/shin-1.1.3-1-x86_64.pkg.tar.zst](https://github.com/bravinevans/shin/releases/download/v1.1.3/shin-1.1.3-1-x86_64.pkg.tar.zst)
```

*(Optional)* Download and verify the SHA-256 checksum first:
```bash
curl -LO [https://github.com/bravinevans/shin/releases/download/v1.1.3/shin-1.1.3-1-x86_64.pkg.tar.zst](https://github.com/bravinevans/shin/releases/download/v1.1.3/shin-1.1.3-1-x86_64.pkg.tar.zst)
curl -LO [https://github.com/bravinevans/shin/releases/download/v1.1.3/shin-1.1.3-1-x86_64.pkg.tar.zst.sha256](https://github.com/bravinevans/shin/releases/download/v1.1.3/shin-1.1.3-1-x86_64.pkg.tar.zst.sha256)
sha256sum -c shin-1.1.3-1-x86_64.pkg.tar.zst.sha256
sudo pacman -U shin-1.1.3-1-x86_64.pkg.tar.zst
```

### Option 2: Build & Install via Arch `makepkg`
Ensure base build tools, OpenSSL, and `pacman` headers are installed:
```bash
sudo pacman -S --needed base-devel rust git openssl pacman
git clone [https://github.com/bravinevans/shin.git](https://github.com/bravinevans/shin.git)
cd shin/packaging
makepkg -si
```

### Option 3: Build from Source Manually
```bash
git clone [https://github.com/bravinevans/shin.git](https://github.com/bravinevans/shin.git)
cd shin
cargo build --release --locked
sudo install -Dm755 target/release/shin /usr/bin/shin
sudo mkdir -p /etc/shin /var/log/shin
sudo touch /var/log/shin.log
sudo chmod 644 /var/log/shin.log
shin --version
shin --help
```

---

## Usage & Command Reference

| Command | Action |
| :--- | :--- |
| `shin -S <pkg>` | Search all enabled sources in parallel and install using priority order |
| `shin -Ss <pkg>` | Search Arch, Chaotic-AUR, BlackArch, and AUR without installing |
| `shin -Syu` | Full sync and system upgrade across official/configured pacman repos |
| `shin -Syu --aur` | Run `pacman -Syu` first, then check and interactively upgrade AUR packages |
| `shin -Sb <pkg>` | Force BlackArch repository only (auto-prompts to enable on first use) |
| `shin -S --chaotic <pkg>` | Force Chaotic-AUR repository only (auto-prompts to enable on first use) |
| `shin -Sa <pkg>` | Force AUR source build only (with mandatory PKGBUILD audit & review) |
| `shin -R <pkg>` | Remove package and unneeded dependencies (`sudo pacman -Rns <pkg>`) |
| `shin -Sc` | Clean `~/.cache/shin/build/*`, sweep partial downloads, and run `pacman -Sc` |
| `shin -Scc` | Deep clean `~/.cache/shin/build/*`, sweep partial downloads, and run `pacman -Scc` |

---

## Core Design Guarantees

1. **Deterministic Source Priority**: Explicit target flags (`-Sb`, `--chaotic`, `-Sa`) always override defaults. Otherwise, `shin` resolves duplicates in strict order: **Arch (`core`/`extra`/`multilib`) > Chaotic-AUR > BlackArch > AUR**.
2. **True Version Comparison**: Uses `alpm::vercmp` directly from `libalpm` to evaluate epochs, `pkgver`, and `pkgrel` accurately.
3. **Lazy Per-Repo Sync (6-Hour TTL)**: Checks the `mtime` of `/var/lib/pacman/sync/<repo>.db`. Databases fresher than 6 hours (`21600s`) skip network sync; stale repos sync individually via an isolated config. Only `-Syu` triggers a global refresh.
4. **Zero-Blind-Trust Security**:
   - Never passes `--force`, `--overwrite`, or `--noconfirm` to AUR builds or package installs.
   - Audits every AUR `PKGBUILD` for 15 distinct high-risk patterns (`curl/wget | bash`, `curl install -dm /usr/bin`, `rm -rf /`, `rm --no-preserve-root`, `base64 -d | eval`, standalone `eval`, `mkfs`/`dd`, `sudo`, `systemctl`, `chmod +x`, `chmod 777`, `LD_PRELOAD=`, setuid/setgid installs, `tar --absolute-names`, and `sha256sums=("SKIP")`) against the **local** cloned `PKGBUILD` (post `git pull` — eliminates the cgit-vs-clone TOCTOU), and displays either the full `PKGBUILD` (first install) or line diff (upgrade) before prompting `[y/N]`.
   - Builds AUR packages strictly as an unprivileged user inside `~/.cache/shin/build/<pkg>`.

## Environment Variables

All paths and privilege-escalation commands can be overridden for testing, `pacman --root` installs, `doas`/`run0`/`sudo-rs` users, or non-default filesystem layouts. Defaults preserve upstream `pacman` behavior on stock Arch.

| Variable | Default | Purpose |
|----------|---------|---------|
| `SHIN_SUDO` | `sudo` | Privilege-escalation binary (`doas`, `run0`, `sudo-rs`, ...) |
| `SHIN_ROOT` | `/` | pacman `RootDir` for `libalpm` |
| `SHIN_DBPATH` | `/var/lib/pacman` | pacman `DBPath` for `libalpm` |
| `SHIN_PACMAN_CONF` | `/etc/pacman.conf` | pacman config file |
| `SHIN_SYNC_DIR` | `/var/lib/pacman/sync` | Sync database directory |
| `SHIN_CONF` | `/etc/shin.conf` | `shin` persistent TOML state |
| `SHIN_LOG` | `/var/log/shin.log` | `shin` structured audit log |

Example — use `doas` and target a chroot at `/mnt/arch`:

```bash
SHIN_SUDO=doas SHIN_ROOT=/mnt/arch SHIN_DBPATH=/mnt/arch/var/lib/pacman shin -S firefox
```
