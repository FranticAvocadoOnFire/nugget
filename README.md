# Nugget Software

GreenNugget's graphical package manager — a Rust/GTK4/libadwaita
frontend in the style of GNOME Software (blueprint §6.5, Phase 2 GUI),
with deviations recorded below.

## What it does (v0.1)

- **Explore** — featured packages on landing, live search over all
  configured repos (core/extra/multilib/chaotic-aur) via `pacman -Ss`,
  with repo + version shown per row and Install/Remove state.
- **Real app icons** — pulled from each package's `.desktop` file
  (`Icon=`, theme-resolved at render). For packages not installed,
  icons are extracted from the downloaded package (files-DB
  `pacman -Fql` discovery when synced, else `bsdtar -tf` listing;
  cached under `~/.cache/nugget/pkgicons/`, download gated at 20 MiB).
  Extraction runs for the featured list and the detail view, not for
  every search row. The same icon appears in the bottom app-info panel.
- **Installed** — explicitly installed packages (`pacman -Qe`).
- **Updates** — pending updates (`pacman -Qu`) with count badge in the
  sidebar; **Update All only** (`pacman -Syu`). There is deliberately
  no per-package update button: partial upgrades are unsupported
  (blueprint §6.3 rule 4). When the pending count changes to a new
  non-zero value, a desktop notification (`notify-send`) announces it.
- **Categories** — Explore chips (Browsers, Development, Audio & Video,
  Office, Graphics, Games, System) backed by curated package lists
  looked up live via `pacman -Si`; typing a search leaves category mode.
- **App info (bottom panel)** — clicking a row's chevron docks the
  package's details under the list (full width): version, repo,
  download/installed size, licenses, groups, dependencies, optional
  deps, conflicts, provides, installed file count (`pacman -Si`,
  falling back to `-Qi`), with its Install/Remove button.
- **Terminal page** — sidebar tab under Updates replaces the main
  section with a full-size terminal. (There used to be a bottom dock
  panel as well; removed by user request 2026-12-10.)
- **GitHub page** — sidebar tab under Terminal: search GitHub
  (`/search/repositories`, stars-sorted), then per repo: **Clone**
  (`git clone --depth 1` into `~/.cache/nugget/github/<owner>__<repo>`),
  **Build** (detected Cargo/Meson/CMake/Make command); for Cargo
  projects **Install** copies the built binary to `~/.local/bin`
  (user-local, no root), and for Meson/CMake/Make projects **Install**
  runs the project's install target system-wide via `pkexec` (the
  confirmation dialog warns prominently that this executes the repo's
  install rules as root). Every step first shows a confirmation dialog naming the
  exact URL / command / destination — nothing from GitHub ever runs
  automatically, and repository install scripts are never executed.
  Set `GITHUB_TOKEN` in the environment to raise API rate limits.
- **Responsive layout** — draggable paned sidebar; content always fills
  the window width (rows shrink/ellipsize instead of overflowing).
- **Operation output** — every install/remove/update runs as
  `pkexec pacman …` with stdout/stderr streamed live into the Terminal
  page, which the UI switches to automatically when an operation
  starts. No new terminal windows. Mutations use `--noconfirm` with stdin on `/dev/null`
  (provider prompts take defaults, as in `greennugget-install`);
  privilege escalation goes through polkit (`pkexec` + agent), never
  by running the UI as root.

## Run it (dev host)

```bash
cargo run            # or: cargo build --release && ./target/release/nugget
cargo test           # backend parser unit tests
./install.sh         # user-local install: binary + green-gem icon + .desktop
                     # entry, so it launches as "Nugget Software" with its icon
```

Host needs: `gtk4` + `libadwaita` (system libraries), `pacman`,
`polkit` (`pkexec`). On a GreenNugget install these are already in the
base image; the binary is shipped in the ISO profile
(`airootfs/usr/bin/nugget`), VM-proven 2026-12-10.

## CLI (`nugget <command>`, blueprint §6.5 P1)

Same binary, no arguments → GUI. Implemented in `src/cli.rs` over the
same `backend.rs`:

- `sync` / `upgrade` / `install` / `remove` / `search [-a]` / `info` /
  `files` / `foreign` / `clean` / `version` — read-only ops never
  escalate; mutations escalate once via `sudo` and run interactively
  (pacman prompts are never auto-answered, §6.3.5). `install` is
  `pacman -Syu --needed <pkgs>`: full-upgrade semantics in the same
  transaction, no partial upgrades (§6.3.4). Exit codes mirror pacman.
- `aur <pkg>` — the §6.2 flow: refuses to run as root (§6.3.1),
  clones/pulls `https://aur.archlinux.org/<pkg>.git` into
  `~/.cache/nugget/aur/<pkg>/`, **shows PKGBUILD + `*.install` for
  review and logs `pkgbuild_sha256` + git HEAD to `review.log`**,
  prompts `[y/N]` (explicit `--no-review` skips the prompt but still
  logs; `--show` stops after display), builds in a clean chroot via
  devtools `extra-x86_64-build` (no host-`makepkg` fallback), then
  `pacman -Syu` + `pacman -U <built.pkg>`. `devtools` is in the image's
  package set for this. Verified on the host: `aur --show`, the
  review-abort gate, and the missing-devtools error path; a full
  chroot build+install awaits the next ISO rebuild/VM proof.

## Design decisions / blueprint deviations

| Decision | Blueprint said | We do | Why |
|---|---|---|---|
| Language | Python + pyalpm (§6.2 P1) | **Rust + GTK4-rs** | User decision 2026-12-10; one codebase for the GNOME-Software-style GUI, memory-safe, no Python runtime questions in the ISO |
| Backend | Direct libalpm calls | **`pacman` subprocess behind `backend.rs`** | Every transaction still goes through libalpm (pacman *is* the libalpm frontend): DB format, hooks, sig checks stay canonical (§6.1). Direct FFI (`alpm` crate) can replace the subprocess layer later without touching the UI |
| Install UX | CLI prompts | **In-window Terminal page**, streamed output | User request; keeps progress/errors visible in-window |
| Scope split | P1 CLI, P2 GUI | GUI first (this), CLI reusing `backend.rs` next | The backend module is UI-independent on purpose |

Still from the blueprint, unchanged: no DB/format forking (§6.1),
full-upgrade discipline (§6.3.4), foreign-package hygiene
(`-Qe`/`-Qq` visibility), root locked UI running unprivileged.

## Roadmap

- [x] Ship in ISO (`airootfs/usr/bin/nugget` + `.desktop`), smoke-test in VM (2026-12-10, see `proofs/TEST-REPORT-NUGGET-SHIP.md`)
- [x] `nugget` CLI (`sync/upgrade/install/remove/search/info/files/foreign/clean/version`) over `backend.rs` (blueprint §6.5 P1) — built + host-smoke-tested; full VM proof at next ISO rebuild
- [x] AUR flow: fetch PKGBUILD → **show for review + hash log** (`review.log`) → prompt → clean-chroot build via devtools, refuse root builds (§6.2/§6.3) — `--show`/abort/devtools-missing paths host-tested; full build+install pending a devtools host/VM
- [x] Icons for not-installed packages (extracted from `.pkg.tar.zst`, files-DB/tarball discovery; featured + detail views)
- [x] Categories (curated Explore chips, live `-Si` lookups)
- [ ] Screenshots, ratings (GNOME Software parity)
- [x] Update notifications (`notify-send` on pending-count change)
- [ ] Progress bars from pacman output
- [ ] Own signed GreenNugget repo support (Phase 3, §6.5) once hosting exists
