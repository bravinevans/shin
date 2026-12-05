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

## v1.1.3 Hardening Log (2026-12-05)

Post-release hardening pass. All changes are committed on `main` and validated by `cargo test` (22 unit tests), `cargo clippy --all-targets -- -D warnings`, and the GitHub Actions `check-and-lint` job.

### Security fixes

**PKGBUILD review TOCTOU eliminated (`install.rs`, `aur_upgrade.rs`).**  
Prior to this fix, `review_aur_pkgbuild` fetched the PKGBUILD from AUR's `cgit` endpoint *before* the `git clone` / `git pull`. `makepkg` then executed the locally-cloned PKGBUILD — a different file if the AUR repository changed between fetch and clone. A malicious contributor with push access to the AUR repository (or a compromised mirror) could therefore have delivered arbitrary code to a user who had reviewed a benign PKGBUILD. Fixed by moving the review to the local `PKGBUILD` after `git pull`, and passing the pre-pull content as the diff baseline.

**Symlink attack on `/tmp/shin-sync-*.conf` (`sync.rs`).**  
The ephemeral single-repo `pacman` config was written with `fs::write` at a predictable path (`/tmp/shin-sync-{repo}.conf`) and then passed to `sudo pacman --config`. An unprivileged local attacker could pre-create that path as a symlink to a root-writable file (e.g. `/etc/sudoers.d/evil`). Fixed by opening with `OpenOptions::new().create_new(true).mode(0o600)` — `O_EXCL | O_CREAT`, mode 0600 — appending a `(pid, nanos)` nonce to the filename, and unlinking after use.

**Path traversal in `aur_build_dir` (`install.rs`).**  
`pkg_name` was used directly in a path join against `~/.cache/shin/build/`. A malicious AUR RPC response containing a name like `../foo` would have escaped the cache directory. Fixed by rejecting empty names, `.`, `..`, names starting with `.`, and names containing `/` or `\\`.

**Missing `provides()` detection in conflict resolution (`resolve.rs`).**  
`detect_candidate_conflict` walked `conflicts()` and `depends()` against the local database via `localdb.pkg(name)` only. A package that `provides=('foo')` — a legitimate installable substitute — was not detected as satisfying a `depends=('foo')` from the incoming candidate. Fixed by adding `find_provider()`, which falls back to scanning `localdb.pkgs()` and matching `provides()` entries.

**Fifteen-pattern PKGBUILD static audit.**  
`audit_pkgbuild` grew from 9 to 15 distinct pattern rules. New rules cover standalone `eval`, `LD_PRELOAD=`, setuid/setgid installs (`install -m 4755`, `chmod 4755`, `chmod u+s`), world-writable modes (`chmod 777`, `chmod a+rwx`), `tar --absolute-names`, `rm --no-preserve-root`, and `sha256sums=('SKIP')`. The last is surfaced as `MEDIUM` (not `HIGH`) because VCS packages legitimately use `SKIP` — the message names the ambiguity explicitly so the user can decide.

**Panic removed on missing `$HOME` in `review_aur_pkgbuild`.**  
Previously: `std::env::var("HOME").expect(...)`. Now: graceful `Option` chain that falls back to showing the full PKGBUILD if the cached-diff lookup cannot be performed. A trust function should not panic.

### CI fixes

**`rust-clippy` and `rustfmt` are not Arch packages.**  
`pacman -Syu --noconfirm --needed rust rust-clippy rustfmt` failed because `rust-clippy` does not exist in `extra`, and `rustfmt` is a virtual package (`rust` and `rustup` both provide it), which drops `--noconfirm` into a provider prompt. Fixed by installing `rustup` and running `rustup default stable` + `rustup component add clippy rustfmt` in both `ci.yml` and `release.yml`, then adding `$HOME/.cargo/bin` to `$GITHUB_PATH`. As a corollary, prior to this fix the `Cargo Clippy` CI step had **never actually run** — the linter was not installed. This was the first push on which the CI's clippy gate was enforced.

**`actions/checkout@v4` → `@v5`.**  
Kills the Node.js 20 deprecation annotation GitHub emits against `checkout@v4`.

### Hygiene

- `.gitignore` gained `/target`, `/packaging/*.pkg.tar.zst*`, `/packaging/shin/`, `/packaging/src/`. Previously-committed build artifacts and nested git repositories were untracked.
- `Cargo.toml`: added `rust-version = "1.80"`, switched `reqwest` from default `native-tls` to `rustls-tls`, trimmed `tokio` from `features = ["full"]` to `["rt-multi-thread", "macros", "process", "fs", "time"]`, and set `[profile.release] { lto = "thin", codegen-units = 16, strip = "symbols" }`. The prior `codegen-units = 1` caused OOM kills during `cargo build --release` on modest hardware.
- `rust-toolchain.toml` pins `channel = "stable"` with `clippy` and `rustfmt` components so local and CI toolchains stay in sync.
- `VERSION` in `main.rs` derives from `env!("CARGO_PKG_VERSION")`; all `User-Agent` strings likewise. No hand-maintained version strings remain.
- `sync_ttl_secs` in `/etc/shin.conf` was previously silently overwritten by `DEFAULT_SYNC_TTL_SECS` on every load. The overwrite was removed; the field now behaves as declared.
- `SHIN_CONF` and `SHIN_LOG` are now overridable, alongside the pre-existing `SHIN_SUDO`, `SHIN_ROOT`, `SHIN_DBPATH`, `SHIN_PACMAN_CONF`, and `SHIN_SYNC_DIR`. All path-returning constants in `config.rs` were converted to `fn() -> String` with a single env-var lookup.
- `$HOME` lookups in `install.rs`, `clean.rs`, and `aur_upgrade.rs` now route through `config::home_dir()`. That function fails loudly on unset `$HOME` instead of falling back to `/tmp`.

### Test coverage

`cargo test` previously reported `0 passed`. It now reports `22 passed`, covering every `audit_pkgbuild` rule — including negative cases like `note=retrieval` for the `eval` word-boundary check, `sha256sums=('abc123')` for the SKIP rule, and commented/blank-line skips.

### End-to-end validation

The release binary was tested against the live AUR on 2026-12-05:

- `shin --help` — all 9 flags rendered, version string correct.
- `shin -Ss firefox` — synced `core` and `extra` in isolation, then listed `repo/name version` + description for all matches.
- `shin -Sa yay-git` — cloned the AUR repo, displayed the full PKGBUILD, correctly flagged `[MEDIUM] Line 24: source integrity disabled via SKIP`, and prompted `Continue with AUR build? [y/N]` (default N).

### Known limitations

- **ABI fragility on the prebuilt `.pkg.tar.zst` release asset.** The binary dynamically links `libalpm.so.16`, `libssl.so.4`, `libgpgme.so.45`, and `libcurl.so.4`. A `pacman` or `openssl` SONAME bump will break previously-published binaries. **The AUR PKGBUILD remains the recommended install path** — a source build links against the user's current libraries.
- **`lazy_sync_repo` still shells out to `sudo pacman -Sy`.** This is by design (we do not call `alpm_trans_*` under a different user's credentials), but it means the first `-Ss` / `-S` / `-Syu` after a 6-hour window will prompt for `sudo` even for pure-search operations.
