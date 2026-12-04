# Engineering Report: `shin` (v1.0.0 – v1.1.3)

**Project:** `shin` — Unified Arch Linux Package Manager Helper  
**Author:** Bravin Evans (`bravinevans`)  
**Repository:** https://github.com/bravinevans/shin  
**Language & Core Libraries:** Rust (2021 Edition), `alpm` (`libalpm` bindings), `tokio`, `reqwest`, `clap`, `nix`

---

## 1. System Architecture

`shin` eliminates repository fragmentation on Arch-based systems by uniting local `libalpm` sync databases (`core`, `extra`, `multilib`, `chaotic-aur`, `blackarch`) with the remote AUR RPC v5 JSON API under a single CLI interface.

### Module Responsibilities
- **`src/main.rs`**: Parses Arch-style flags (`-S`, `-Ss`, `-Syu`, `-Syu --aur`, `-Sb`, `-S --chaotic`, `-Sa`, `-R`, `-Sc`, `-Scc`) via `clap` derive and orchestrates the lifecycle across modules.
- **`src/config.rs`**: Manages `/etc/shin.conf` (TOML state) and inspects `/etc/pacman.conf`. Implements one-time interactive onboarding (`ensure_blackarch_enabled`, `ensure_chaotic_enabled`) and appends structured audit records to `/var/log/shin.log`.
- **`src/sync.rs`**: Enforces the 6-hour (`21600s`) per-repository Time-To-Live (TTL) by inspecting filesystem modification timestamps (`mtime`) on `/var/lib/pacman/sync/<repo>.db`.
- **`src/search.rs`**: Executes local `libalpm` database queries and asynchronous AUR RPC v5 HTTP requests concurrently via `tokio::join!`, deduplicating results by priority and `alpm::vercmp`.
- **`src/trust.rs`**: Verifies binary package signatures/keyrings and performs static security analysis + full/diff terminal presentation for AUR `PKGBUILD` files.
- **`src/resolve.rs`**: Inspects `libalpm` `localdb` and `syncdb` dependency/conflict graphs and presents the interactive **SMART ASK** prompt instead of forcing overwrites.
- **`src/install.rs`**: Wraps `sudo pacman -S` / `sudo pacman -Rns` with inherited stdio and executes unprivileged AUR builds in `~/.cache/shin/build/<pkg>` via `git` and `makepkg -si`.
- **`src/aur_upgrade.rs`**: Identifies foreign packages absent from all sync databases, checks upstream AUR versions, renders `PKGBUILD` diffs, and upgrades approved packages one by one.
- **`src/clean.rs`**: Purges `~/.cache/shin/build/*`, sweeps orphaned `download-*` artifacts in `/var/cache/pacman/pkg/`, and delegates cache pruning to `pacman -Sc` / `-Scc`.

---

## 2. Build & Verification Workflow

1. **Scaffold & Dependency Verification (`v0.1.0`)**: Established the initial module skeleton linked against system `libalpm` (`alpm = "4.0"`) and OpenSSL (`reqwest`).
2. **Incremental Module Implementation**:
   - Wired `main.rs` + `config.rs` first to validate CLI flag parsing (`--help`) and `/etc/pacman.conf` section detection.
   - Implemented `sync.rs` and verified per-repo freshness checks (`core` synced when stale while fresh `extra` skipped network I/O).
   - Implemented `search.rs` and verified parallel search ranking (`extra/nmap` prioritized above `aur/nmap-git`).
   - Implemented `trust.rs`, `resolve.rs`, and `install.rs`, stripped unused `thiserror` dependency to achieve zero compiler warnings, and installed the optimized release binary (`v1.0.0`).
3. **Feature Expansion, Hardening & Packaging (`v1.1.0` – `v1.1.3`)**: Added `shin -Syu --aur` (`aur_upgrade.rs`), cache cleanup (`clean.rs`), `makepkg` packaging (`shin 1.1.2-1` / `1.1.3-1`), and separated `--chaotic` from `-Sc` cache cleaning.

---

## 3. Issues Encountered & Engineering Fixes

### Issue 1: Single-Repository Sync Isolation
- **Problem**: Standard `pacman -Sy` refreshes every configured repository globally, violating the per-repo lazy sync requirement (e.g., `shin -Sb nmap` must sync only `blackarch` if stale without touching `core` or `chaotic-aur`).
- **Fix**: In `src/sync.rs` (`build_single_repo_pacman_conf`), `shin` dynamically extracts `[options]` and the single stale `[<repo>]` block from `/etc/pacman.conf` into a temporary config `/tmp/shin-sync-<repo>.conf`, runs `sudo pacman -Sy --config /tmp/shin-sync-<repo>.conf`, and removes the temporary file immediately afterward.

### Issue 2: Duplicate PKGBUILD Review During `shin -Syu --aur` (`v1.1.0` -> `v1.1.1`)
- **Problem**: During AUR system upgrades, `aur_upgrade::upgrade_aur_packages()` fetched, audited, diffed, and prompted `Continue? [y/N]`, and then called `install::build_and_install_aur()`, which invoked `trust::review_aur_pkgbuild()` a second time for the exact same package.
- **Fix**: Added a `skip_review: bool` parameter to `install::build_and_install_aur(pkg_name, skip_review)` alongside a process-wide `OnceLock<Mutex<HashSet<String>>>` approval cache in `trust.rs`. `aur_upgrade.rs` passes `skip_review = true` after its diff review succeeds, while direct `shin -Sa <pkg>` installs pass `skip_review = false` to retain single-pass mandatory review.

### Issue 3: Partial `download-*` Files Crashing `pacman -Sc` (`v1.1.1` -> `v1.1.2`)
- **Problem**: Interrupting package downloads with `Ctrl+C` left 86 partial `download-*` temporary files/directories inside `/var/cache/pacman/pkg/`. When running `shin -Sc`, `pacman -Sc` failed with repeated `error: could not open file /var/cache/pacman/pkg/download-...: Error reading fd 8` and exited non-zero.
- **Fix**: Updated `src/clean.rs` (`clean_partial_pacman_downloads`) to scan `/var/cache/pacman/pkg/` for entries prefixed with `download-` and remove them via `sudo rm -rf` before invoking `pacman -Sc` or `-Scc`. Additionally, `clean_caches()` logs a warning instead of aborting if `pacman -Sc` exits non-zero after `~/.cache/shin/build` has already been cleaned.

### Issue 4: LTO Symbol Stripping Conflict in Arch `makepkg` (`v1.1.2`)
- **Problem**: Arch Linux enables `-flto=auto` globally in `/etc/makepkg.conf`, which can conflict with Rust `cdylib`/`staticlib` C-ABI bindings (`alpm-sys`).
- **Fix**: Added `options=('!lto')` in `packaging/PKGBUILD`, producing a clean `shin 1.1.2-1` package tracked by `pacman`.

### Issue 5: `-Sc` Flag Collision Between Chaotic-AUR and Cache Cleaning (`v1.1.2` -> `v1.1.3`)
- **Problem**: Overloading `-Sc` to mean both "install from Chaotic-AUR" (with `<pkg>`) and "clean package cache" (without `<pkg>`) risked confusing Arch users accustomed to `pacman -Sc`.
- **Fix**: Separated Chaotic-AUR targeting onto `--chaotic` (`shin -S --chaotic <pkg>`) and dedicated `-c` / `--clean` (`shin -Sc` and `shin -Scc`) strictly to cache cleanup, rejecting positional `<pkg>` arguments when `-Sc` is passed.

---

## 4. Static Safety Audit

Before every release build, `src/` is audited to guarantee zero unsafe bypass flags or unfinished stubs:
```bash
grep -rnE -- '--force|--overwrite|--noconfirm|todo!|unimplemented!|panic!' src/
```
- **Result (`v1.1.3`)**: `0` matches across all 9 source modules.
