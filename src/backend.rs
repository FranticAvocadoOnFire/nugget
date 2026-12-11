//! Package operations for Nugget Software.
//!
//! Every transaction is delegated to `pacman` (and therefore to libalpm,
//! the local database, hooks, signature checking and version comparison).
//! This module never manipulates the pacman database itself — see
//! blueprint §6.1/6.4 for why a frontend must not fork libalpm formats.
//! Mutations run through `pkexec` (polkit agent prompt) with stdin on
//! /dev/null and `--noconfirm`, matching `greennugget-install`: provider
//! prompts then take their defaults instead of hanging a GUI with no tty.

use std::collections::HashSet;
use std::process::Command;

/// One package as shown in a list row.
#[derive(Clone, Debug, Default)]
pub struct Pkg {
    pub name: String,
    pub version: String,
    /// Repository name (`extra`, `chaotic-aur`, …); empty for installed-only.
    pub repo: String,
    pub summary: String,
    pub installed: bool,
    /// `Icon=` from the package's .desktop file (name or absolute path),
    /// filled by `enrich_icons`; None -> generic package glyph in the UI.
    pub icon: Option<String>,
}

/// Full detail view data (`pacman -Si` or `-Qi`).
#[derive(Clone, Debug, Default)]
pub struct PkgDetail {
    pub name: String,
    pub version: String,
    pub description: String,
    pub repo: String,
    pub download_size: String,
    pub installed_size: String,
    pub depends: Vec<String>,
    pub optional_deps: Vec<String>,
    pub conflicts: Vec<String>,
    pub provides: Vec<String>,
    pub licenses: Vec<String>,
    pub groups: Vec<String>,
    /// Installed file count (`pacman -Ql`), when installed.
    pub files: Option<usize>,
    /// Resolved icon: theme name or absolute path (extracted icons live
    /// under ~/.cache/nugget/pkgicons/<pkg>/).
    pub icon: Option<String>,
}

/// Curated Explore categories: label -> package names looked up live
/// via `pacman -Si` (renamed/removed packages are skipped). Deliberately
/// small lists of well-known Arch repo packages, not AUR.
pub const CATEGORIES: &[(&str, &[&str])] = &[
    ("Browsers", &["firefox", "chromium"]),
    ("Development", &["git", "rust", "neovim", "python", "jq"]),
    ("Audio & Video", &["vlc", "mpv", "audacity", "ffmpeg"]),
    ("Office", &["libreoffice-fresh", "evince"]),
    ("Graphics", &["gimp", "inkscape", "krita", "blender"]),
    ("Games", &["steam", "supertux", "minetest"]),
    ("System", &["htop", "fastfetch", "timeshift", "fwupd"]),
];

/// Packages shown on the Explore page before any search, GNOME-Software
/// style. Looked up live via `pacman -Si`, so nothing here can go stale
/// beyond a renamed/removed package (those are skipped).
pub const FEATURED: &[&str] = &[
    "hyprland",
    "firefox",
    "libreoffice-fresh",
    "foot",
    "thunar",
    "gnome-text-editor",
    "loupe",
    "file-roller",
];

fn run(cmd: &[&str]) -> Result<String, String> {
    let out = Command::new(cmd[0])
        .args(&cmd[1..])
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|e| format!("failed to run {}: {e}", cmd[0]))?;
    // `pacman -Qu` exits 1 when there are no updates; callers that care
    // about exit codes check them explicitly. Here stdout is the payload.
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// `pacman -Ss <term>` — search all configured repositories (no icon
/// enrichment; used by the CLI where icons are irrelevant).
pub fn search_repos_lite(term: &str) -> Result<Vec<Pkg>, String> {
    let term = term.trim();
    if term.is_empty() {
        return Ok(Vec::new());
    }
    let out = run(&["pacman", "-Ss", term])?;
    let mut pkgs = parse_ss(&out);
    let installed = installed_names();
    for p in &mut pkgs {
        p.installed = installed.contains(&p.name);
    }
    Ok(pkgs)
}

/// `pacman -Ss <term>` with icon enrichment (GUI).
pub fn search_repos(term: &str) -> Result<Vec<Pkg>, String> {
    let mut pkgs = search_repos_lite(term)?;
    enrich_icons(&mut pkgs);
    Ok(pkgs)
}

/// Featured packages for the Explore landing page.
pub fn featured() -> Result<Vec<Pkg>, String> {
    let installed = installed_names();
    let mut pkgs = Vec::new();
    for name in FEATURED {
        if let Ok(d) = detail(name) {
            pkgs.push(Pkg {
                name: d.name.clone(),
                version: d.version.clone(),
                repo: d.repo.clone(),
                summary: d.description.clone(),
                installed: installed.contains(&d.name),
                icon: d.icon.clone(),
            });
        }
    }
    enrich_icons(&mut pkgs);
    Ok(pkgs)
}

pub fn installed_names() -> HashSet<String> {
    match run(&["pacman", "-Qq"]) {
        Ok(out) => out.lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect(),
        Err(_) => HashSet::new(),
    }
}

/// Explicitly installed packages (`pacman -Qe`) for the Installed page.
/// Summary/repo are left empty (enriching 100+ packages would mean a
/// `pacman -Qi` per package); the detail page fills them on demand.
pub fn list_installed() -> Result<Vec<Pkg>, String> {
    let out = run(&["pacman", "-Qe"])?;
    let mut pkgs = parse_q(&out);
    pkgs.sort_by(|a, b| a.name.cmp(&b.name));
    enrich_icons(&mut pkgs);
    Ok(pkgs)
}

/// Available updates (`pacman -Qu`). NOTE: per blueprint §6.3 rule 4 the
/// GUI only offers a full-system upgrade, never per-package updates.
pub fn list_updates() -> Result<Vec<Pkg>, String> {
    let out = run(&["pacman", "-Qu"])?;
    let mut pkgs = parse_qu(&out);
    enrich_icons(&mut pkgs);
    Ok(pkgs)
}

/// `pacman -Si <name>`, falling back to `-Qi` for foreign/local packages.
/// Also resolves the app icon: on-disk .desktop, then files-DB discovery,
/// then (single-package view only) extraction from the downloaded package.
pub fn detail(name: &str) -> Result<PkgDetail, String> {
    let out = run(&["pacman", "-Si", name])?;
    let mut d = parse_info(&out);
    if d.name.is_empty() {
        let out = run(&["pacman", "-Qi", name])?;
        d = parse_info(&out);
        if d.name.is_empty() {
            return Err(format!("no package named {name}"));
        }
    }
    if d.icon.is_none() {
        let (icon, _) = desktop_icon_and_name(name, files_db_present());
        d.icon = icon;
    }
    if d.icon.is_none() {
        d.icon = extract_icon_from_pkg(name, &d.download_size);
    }
    // File count when installed (pacman -Ql fails for repo-only pkgs).
    if let Ok(out) = run(&["pacman", "-Ql", name]) {
        let n = out.lines().count();
        if n > 0 {
            d.files = Some(n);
        }
    }
    Ok(d)
}

/// `pacman -Si`/`-Qi` detail WITHOUT icon enrichment/extraction
/// (CLI `info`: must stay fast and offline-friendly).
pub fn detail_lite(name: &str) -> Result<PkgDetail, String> {
    let out = run(&["pacman", "-Si", name])?;
    let mut d = parse_info(&out);
    if d.name.is_empty() {
        let out = run(&["pacman", "-Qi", name])?;
        d = parse_info(&out);
        if d.name.is_empty() {
            return Err(format!("no package named {name}"));
        }
    }
    if let Ok(out) = run(&["pacman", "-Ql", name]) {
        let n = out.lines().filter(|l| !l.trim().is_empty()).count();
        if n > 0 {
            d.files = Some(n);
        }
    }
    Ok(d)
}

/// Foreign (non-repo) packages: `pacman -Qqm` (AUR hygiene, §6.3.6).
pub fn foreign_packages() -> Vec<String> {
    match run(&["pacman", "-Qqm"]) {
        Ok(out) => out.lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect(),
        Err(_) => Vec::new(),
    }
}

/// Files owned by an installed package (`pacman -Ql`).
pub fn owned_files(name: &str) -> Result<String, String> {
    let out = run(&["pacman", "-Ql", name])?;
    if out.trim().is_empty() {
        return Err(format!("{name} is not installed (pacman -Ql returned nothing)"));
    }
    Ok(out)
}

/// Files a repo package would install (`pacman -Fl`; needs the files DB).
pub fn repo_owning_files(name: &str) -> Result<String, String> {
    let out = run(&["pacman", "-Fl", name])?;
    if out.trim().is_empty() {
        return Err(format!("no repo package {name} owns files there (files DB synced?)"));
    }
    Ok(out)
}

/// First line of `pacman -V` (CLI `version`).
pub fn pacman_version() -> String {
    run(&["pacman", "-V"])
        .ok()
        .and_then(|o| {
            o.lines()
                .find_map(|l| l.find("Pacman v").map(|i| l[i..].trim().to_string()))
        })
        .unwrap_or_else(|| "pacman (unknown version)".to_string())
}

/// Packages for one Explore category (see CATEGORIES), looked up live.
pub fn search_category(label: &str) -> Result<Vec<Pkg>, String> {
    let Some((_, names)) = CATEGORIES.iter().find(|(l, _)| *l == label) else {
        return Err(format!("unknown category {label}"));
    };
    let installed = installed_names();
    let mut pkgs = Vec::new();
    for name in *names {
        if let Ok(d) = detail(name) {
            pkgs.push(Pkg {
                name: d.name.clone(),
                version: d.version.clone(),
                repo: d.repo.clone(),
                summary: d.description.clone(),
                installed: installed.contains(&d.name),
                icon: d.icon.clone(),
            });
        }
    }
    Ok(pkgs)
}

// ---------------------------------------------------------------------------
// App icons from .desktop files
// ---------------------------------------------------------------------------

/// Parse `Icon=` and `Name=` (first occurrence of each, `[Desktop Entry]`
/// or later sections) from .desktop file contents.
pub fn parse_desktop(contents: &str) -> (Option<String>, Option<String>) {
    let (mut icon, mut name) = (None, None);
    for line in contents.lines() {
        let line = line.trim();
        if icon.is_none() {
            if let Some(v) = line.strip_prefix("Icon=") {
                if !v.trim().is_empty() {
                    icon = Some(v.trim().to_string());
                }
            }
        }
        if name.is_none() {
            if let Some(v) = line.strip_prefix("Name=") {
                if !v.trim().is_empty() {
                    name = Some(v.trim().to_string());
                }
            }
        }
        if icon.is_some() && name.is_some() {
            break;
        }
    }
    (icon, name)
}

fn read_desktop(path: &str) -> (Option<String>, Option<String>) {
    std::fs::read_to_string(path)
        .map(|c| parse_desktop(&c))
        .unwrap_or((None, None))
}

/// Icon (+ display name) for a package, from its .desktop file on disk.
/// Fast path: `/usr/share/applications/<pkg>.desktop`. Fallback:
/// `pacman -Ql <pkg>` to find the package's desktop files (installed
/// packages only), then the pacman files DB (`pacman -Fql`, when synced)
/// to find the same icon file already shipped by an installed package.
/// Returns `(None, None)` when nothing is on disk — the UI then shows
/// the generic glyph (detail view/featured list extract from the
/// package instead, see `extract_icon_from_pkg`).
pub fn desktop_icon_and_name(pkg: &str, use_files_db: bool) -> (Option<String>, Option<String>) {
    let direct = format!("/usr/share/applications/{pkg}.desktop");
    if std::path::Path::new(&direct).exists() {
        let r = read_desktop(&direct);
        if r.0.is_some() {
            return r;
        }
    }
    let Ok(out) = run(&["pacman", "-Ql", pkg]) else {
        return (None, None);
    };
    let mut paths: Vec<String> = out
        .lines()
        .filter_map(|l| {
            let p = l.split_whitespace().nth(1)?;
            if p.starts_with("usr/share/applications/") && p.ends_with(".desktop") {
                Some(p.to_string())
            } else {
                None
            }
        })
        .collect();
    paths.sort();
    let stem = format!("{pkg}.desktop");
    // Prefer the exact <pkg>.desktop, then the first (sorted) entry.
    paths.sort_by_key(|p| p.rsplit('/').next() != Some(stem.as_str()));
    let mut fallback_name: Option<String> = None;
    for p in &paths {
        let (icon, name) = read_desktop(&format!("/{p}"));
        if fallback_name.is_none() {
            fallback_name = name.clone();
        }
        if icon.is_some() {
            return (icon, fallback_name.or(name));
        }
    }
    // Files-DB stage: `pacman -Fql <pkg>` lists the repo package's files
    // without installing. If the identical icon file is already on disk
    // (shipped by another package), use it.
    if use_files_db {
        let files = repo_files(pkg);
        if !files.is_empty() {
            let stems = desktop_stems(&files);
            let stem_refs: Vec<&str> = stems.iter().map(|s| s.as_str()).collect();
            if let Some(member) = find_icon_member(&files, &stem_refs) {
                let abs = format!("/{member}");
                if std::path::Path::new(&abs).exists() {
                    return (Some(abs), fallback_name);
                }
            }
        }
    }
    (None, fallback_name)
}

/// True when a pacman files database has been synced (`pacman -Fy`
/// drops `/var/lib/pacman/sync/<repo>.files`; root-owned, so presence
/// is the cheap check — actually running -Fql per package is not).
pub fn files_db_present() -> bool {
    std::fs::read_dir("/var/lib/pacman/sync")
        .map(|rd| {
            rd.flatten()
                .any(|e| e.file_name().to_string_lossy().ends_with(".files"))
        })
        .unwrap_or(false)
}

/// `pacman -Fql <pkg>` — file list of a repo package from the files DB.
/// Empty when the DB is not synced or the package is unknown.
pub fn repo_files(pkg: &str) -> Vec<String> {
    match run(&["pacman", "-Fql", pkg]) {
        Ok(out) => out
            .lines()
            .map(|l| l.trim().to_string())
            .filter(|l| !l.is_empty())
            .collect(),
        Err(_) => Vec::new(),
    }
}

fn basename_stem(path: &str) -> String {
    let base = path.rsplit('/').next().unwrap_or(path);
    match base.rsplit_once('.') {
        Some((stem, _ext)) => stem.to_string(),
        None => base.to_string(),
    }
}

/// Stems of all `.desktop` files in a file list.
pub fn desktop_stems(files: &[String]) -> Vec<String> {
    let mut stems: Vec<String> = files
        .iter()
        .filter(|f| f.ends_with(".desktop"))
        .map(|f| basename_stem(f))
        .collect();
    stems.sort();
    stems.dedup();
    stems
}

/// Best icon file in a file list for any of `stems`: under `icons/` or
/// `pixmaps/`, preferring svg, then hicolor, then shortest path.
pub fn find_icon_member(files: &[String], stems: &[&str]) -> Option<String> {
    let mut cands: Vec<&String> = files
        .iter()
        .filter(|f| {
            (f.contains("/icons/") || f.starts_with("usr/share/pixmaps/"))
                && (f.ends_with(".svg") || f.ends_with(".png") || f.ends_with(".xpm"))
                && stems.contains(&basename_stem(f).as_str())
        })
        .collect();
    cands.sort_by_key(|f| {
        let ext_rank = if f.ends_with(".svg") {
            0
        } else if f.ends_with(".png") {
            1
        } else {
            2
        };
        (!f.contains("hicolor"), ext_rank, f.len())
    });
    cands.first().map(|s| (*s).clone())
}

/// Parse a pacman size string ("1.45 MiB", "80.00 KiB", "Unknown") to bytes.
pub fn parse_size_bytes(s: &str) -> u64 {
    let mut it = s.split_whitespace();
    let (num, unit) = match (it.next(), it.next()) {
        (Some(n), Some(u)) => (n, u),
        _ => return u64::MAX,
    };
    let v: f64 = match num.parse() {
        Ok(v) => v,
        Err(_) => return u64::MAX,
    };
    let mul: f64 = match unit {
        "B" => 1.0,
        "KiB" => 1024.0,
        "MiB" => 1024.0 * 1024.0,
        "GiB" => 1024.0 * 1024.0 * 1024.0,
        "TiB" => 1024.0f64.powi(4),
        _ => return u64::MAX,
    };
    (v * mul) as u64
}

/// Pick the target package's own URL out of `pacman -Sp <pkg>` output
/// (dependencies are listed too, and `<pkg>-dep` names must not match:
/// the character after `<pkg>-` must be a digit starting the version).
pub fn pkg_url_from_sp(output: &str, pkg: &str) -> Option<String> {
    let prefix = format!("{pkg}-");
    output.lines().find_map(|line| {
        let url = line.trim();
        let base = url.rsplit('/').next().unwrap_or(url);
        if base.starts_with(&prefix)
            && base[prefix.len()..].chars().next().map_or(false, |c| c.is_ascii_digit())
            && base.contains(".pkg.tar.zst")
        {
            Some(url.to_string())
        } else {
            None
        }
    })
}

fn list_tar_members(pkgpath: &std::path::Path) -> Option<Vec<String>> {
    let attempts: Vec<Vec<&str>> = vec![
        vec!["bsdtar", "-tf"],
        vec!["tar", "-I", "zstd", "-tf"],
    ];
    for mut argv in attempts {
        argv.push(pkgpath.to_str()?);
        if let Ok(out) = Command::new(argv[0]).args(&argv[1..]).output() {
            if out.status.success() {
                return Some(
                    String::from_utf8_lossy(&out.stdout)
                        .lines()
                        .map(|l| l.trim().to_string())
                        .filter(|l| !l.is_empty())
                        .collect(),
                );
            }
        }
    }
    None
}

/// Extract a package's app icon into
/// `~/.cache/nugget/pkgicons/<pkg>/<iconfile>` and return its path.
/// Sources the file list from the pacman files DB when synced, else
/// from `bsdtar -tf` on the downloaded package. Packages over 20 MiB
/// download size are skipped (libreoffice being the obvious case).
/// Any failure yields None (generic glyph) — this must never panic.
pub fn extract_icon_from_pkg(pkg: &str, download_size: &str) -> Option<String> {
    const MAX_DOWNLOAD: u64 = 20 * 1024 * 1024;
    if parse_size_bytes(download_size) > MAX_DOWNLOAD {
        return None;
    }
    let home = std::env::var("HOME").ok()?;
    let base = std::path::PathBuf::from(home)
        .join(".cache/nugget/pkgicons")
        .join(pkg);
    // Cache hit: an icon we extracted earlier.
    if let Ok(rd) = std::fs::read_dir(&base) {
        for e in rd.flatten() {
            let p = e.path();
            let ext = p.extension().and_then(|x| x.to_str()).unwrap_or("");
            if ["svg", "png", "xpm"].contains(&ext) {
                return Some(p.to_string_lossy().into_owned());
            }
        }
    }
    std::fs::create_dir_all(&base).ok()?;

    let sp = run(&["pacman", "-Sp", pkg]).ok()?;
    let url = pkg_url_from_sp(&sp, pkg)?;
    let (pkgpath, downloaded) = match url.strip_prefix("file://") {
        Some(local) => (std::path::PathBuf::from(local), false),
        None => {
            let dest = base.join("pkg.tar.zst");
            let st = Command::new("curl")
                .args(["-fsSL", "--max-time", "180", "-o"])
                .arg(&dest)
                .arg(&url)
                .status()
                .ok()?;
            if !st.success() {
                let _ = std::fs::remove_file(&dest);
                return None;
            }
            (dest, true)
        }
    };

    // File list: files DB when synced, tarball listing otherwise.
    let mut members = if files_db_present() {
        repo_files(pkg)
    } else {
        Vec::new()
    };
    if members.is_empty() {
        members = list_tar_members(&pkgpath)?;
    }
    if members.is_empty() {
        if downloaded {
            let _ = std::fs::remove_file(&pkgpath);
        }
        return None;
    }

    let extract_dir = base.join("extract");
    std::fs::create_dir_all(&extract_dir).ok()?;
    let extract_members = |ms: &[String]| {
        let st = Command::new("bsdtar")
            .arg("-xf")
            .arg(&pkgpath)
            .arg("-C")
            .arg(&extract_dir)
            .args(ms)
            .status();
        matches!(st, Ok(s) if s.success())
    };

    // 1) Extract .desktop files, parse the real Icon= name.
    let mut desktops: Vec<String> = members
        .iter()
        .filter(|f| f.ends_with(".desktop"))
        .cloned()
        .collect();
    desktops.sort_by_key(|p| basename_stem(p) != pkg);
    if !desktops.is_empty() {
        extract_members(&desktops);
    }
    let mut stems: Vec<String> = vec![pkg.to_string()];
    for d in &desktops {
        stems.push(basename_stem(d));
        let (icon, _) = read_desktop(&extract_dir.join(d).to_string_lossy());
        if let Some(ic) = icon {
            if !ic.starts_with('/') {
                stems.insert(0, ic);
            }
            break;
        }
    }

    // 2) Find + extract the icon file itself.
    let stem_refs: Vec<&str> = stems.iter().map(|s| s.as_str()).collect();
    let member = find_icon_member(&members, &stem_refs)?;
    if !extract_members(std::slice::from_ref(&member)) {
        let _ = std::fs::remove_dir_all(&extract_dir);
        if downloaded {
            let _ = std::fs::remove_file(&pkgpath);
        }
        return None;
    }
    let src = extract_dir.join(&member);
    let dest = base.join(member.rsplit('/').next()?);
    std::fs::copy(&src, &dest).ok()?;
    let _ = std::fs::remove_dir_all(&extract_dir);
    if downloaded {
        let _ = std::fs::remove_file(&pkgpath);
    }
    Some(dest.to_string_lossy().into_owned())
}

/// Fill `icon` (and empty summaries, from the desktop `Name=`) for a list.
pub fn enrich_icons(pkgs: &mut Vec<Pkg>) {
    let use_db = files_db_present();
    for p in pkgs.iter_mut() {
        let (icon, name) = desktop_icon_and_name(&p.name, use_db);
        if p.icon.is_none() {
            p.icon = icon;
        }
        if p.summary.is_empty() {
            if let Some(n) = name {
                p.summary = n;
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Mutating commands. Returned as (program, args) so the UI can stream them
// into the Terminal page exactly as run.
// ---------------------------------------------------------------------------

pub fn install_command(pkg: &str) -> (String, Vec<String>) {
    (
        "pkexec".into(),
        vec!["pacman".into(), "-S".into(), "--needed".into(), "--noconfirm".into(), pkg.into()],
    )
}

pub fn remove_command(pkg: &str) -> (String, Vec<String>) {
    (
        "pkexec".into(),
        vec!["pacman".into(), "-Rns".into(), "--noconfirm".into(), pkg.into()],
    )
}

pub fn update_all_command() -> (String, Vec<String>) {
    (
        "pkexec".into(),
        vec!["pacman".into(), "-Syu".into(), "--noconfirm".into()],
    )
}

// ---------------------------------------------------------------------------
// CLI support: live (interactive) execution + privilege handling.
// Unlike the GUI commands above (pkexec + --noconfirm + /dev/null stdin),
// the CLI inherits the terminal: pacman prompts are answered by the user,
// never auto-answered (blueprint §6.3.5). Mutations escalate ONCE via
// sudo (pkexec fallback) — §6.5 global rules.
// ---------------------------------------------------------------------------

/// Parse the real UID out of `/proc/self/status` content (`Uid:\t1000\t1000...`).
pub fn parse_uid_status(status: &str) -> Option<u32> {
    for line in status.lines() {
        if let Some(rest) = line.strip_prefix("Uid:") {
            return rest.split_whitespace().next()?.parse().ok();
        }
    }
    None
}

/// Effective UID of this process (Linux `/proc/self/status`; falls back to
/// `$USER == "root"` where /proc is unavailable).
pub fn euid() -> u32 {
    if let Ok(s) = std::fs::read_to_string("/proc/self/status") {
        if let Some(u) = parse_uid_status(&s) {
            return u;
        }
    }
    if std::env::var("USER").map(|u| u == "root").unwrap_or(false) { 0 } else { 1000 }
}

pub fn is_root() -> bool {
    euid() == 0
}

/// Run a command attached to the terminal (stdin/stdout/stderr inherited),
/// optionally escalating once via sudo (pkexec if sudo is absent).
/// Returns the child's exit code (1 if it could not be spawned/run).
pub fn run_live(args: &[String], escalate: bool) -> i32 {
    if args.is_empty() {
        return 2;
    }
    let mut full: Vec<String> = Vec::new();
    if escalate && !is_root() {
        if std::path::Path::new("/usr/bin/sudo").exists() {
            full.push("sudo".into());
        } else if std::path::Path::new("/usr/bin/pkexec").exists() {
            full.push("pkexec".into());
        } else {
            eprintln!("nugget: need root for this operation, but neither sudo nor pkexec is available");
            return 1;
        }
    }
    full.extend(args.iter().cloned());
    match Command::new(&full[0]).args(&full[1..]).status() {
        Ok(st) => st.code().unwrap_or(1),
        Err(e) => {
            eprintln!("nugget: failed to run {}: {e}", full[0]);
            1
        }
    }
}

// ---------------------------------------------------------------------------
// AUR RPC (v5) via curl — search/info without an HTTP-client dependency.
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Default, PartialEq)]
pub struct AurPkg {
    pub name: String,
    pub version: String,
    pub description: String,
    pub votes: i64,
}

fn url_encode_component(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'.' | b'_' | b'~' | b'-' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

fn curl_get(url: &str) -> Result<String, String> {
    let out = Command::new("curl")
        .args(["-fsSL", "--max-time", "30", url])
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|e| format!("failed to run curl: {e}"))?;
    if !out.status.success() {
        return Err(format!("curl failed ({}) for {url}", out.status));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Parse an AUR RPC v5 response body into packages.
pub fn parse_aur_rpc(out: &str) -> Vec<AurPkg> {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(out) else {
        return Vec::new();
    };
    let Some(results) = v.get("results").and_then(|r| r.as_array()) else {
        return Vec::new();
    };
    results
        .iter()
        .filter_map(|r| {
            let name = r.get("Name")?.as_str()?.to_string();
            Some(AurPkg {
                name,
                version: r.get("Version").and_then(|x| x.as_str()).unwrap_or("").to_string(),
                description: r.get("Description").and_then(|x| x.as_str()).unwrap_or("").to_string(),
                votes: r.get("NumVotes").and_then(|x| x.as_i64()).unwrap_or(0),
            })
        })
        .collect()
}

/// AUR search (`/rpc/v5/search/<term>`).
pub fn aur_search(term: &str) -> Result<Vec<AurPkg>, String> {
    let term = term.trim();
    if term.is_empty() {
        return Ok(Vec::new());
    }
    let url = format!("https://aur.archlinux.org/rpc/v5/search/{}", url_encode_component(term));
    Ok(parse_aur_rpc(&curl_get(&url)?))
}

/// AUR info for one package (`/rpc/v5/info/<pkg>`); None when not found.
pub fn aur_info(name: &str) -> Result<Option<AurPkg>, String> {
    let url = format!("https://aur.archlinux.org/rpc/v5/info/{}", url_encode_component(name));
    let pkgs = parse_aur_rpc(&curl_get(&url)?);
    Ok(pkgs.into_iter().next())
}

// ---------------------------------------------------------------------------
// Parsers (pure functions, unit-tested below)
// ---------------------------------------------------------------------------

/// Parse `pacman -Ss` output:
/// ```text
/// extra/firefox 161.0.1-1
///     Firefox web browser
/// ```
/// Wrapped description continuation lines (indented) are joined.
pub fn parse_ss(out: &str) -> Vec<Pkg> {
    let mut pkgs = Vec::new();
    let mut lines = out.lines().peekable();
    while let Some(line) = lines.next() {
        if line.starts_with(' ') || line.is_empty() {
            continue;
        }
        let mut parts = line.splitn(2, ' ');
        let (repo_name, version) = match (parts.next(), parts.next()) {
            (Some(rn), Some(v)) if rn.contains('/') => (rn, v.trim().to_string()),
            _ => continue,
        };
        let (repo, name) = repo_name.split_once('/').unwrap();
        let mut summary = String::new();
        while let Some(next) = lines.peek() {
            if next.starts_with(' ') || next.starts_with('\t') {
                if !summary.is_empty() {
                    summary.push(' ');
                }
                summary.push_str(next.trim());
                lines.next();
            } else {
                break;
            }
        }
        pkgs.push(Pkg {
            name: name.to_string(),
            version,
            repo: repo.to_string(),
            summary,
            installed: false,
            icon: None,
        });
    }
    pkgs
}

/// Parse `pacman -Q` / `-Qe` output: `<name> <version>` per line.
pub fn parse_q(out: &str) -> Vec<Pkg> {
    out.lines()
        .filter_map(|l| {
            let mut it = l.split_whitespace();
            match (it.next(), it.next()) {
                (Some(name), Some(version)) => Some(Pkg {
                    name: name.to_string(),
                    version: version.to_string(),
                    installed: true,
                    ..Default::default()
                }),
                _ => None,
            }
        })
        .collect()
}

/// Parse `pacman -Qu` output: `<name> <old> -> <new>` per line.
pub fn parse_qu(out: &str) -> Vec<Pkg> {
    out.lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split_whitespace().collect();
            if f.len() >= 4 && f[2] == "->" {
                Some(Pkg {
                    name: f[0].to_string(),
                    version: f[3].to_string(),
                    summary: format!("{} -> {}", f[1], f[3]),
                    icon: None,
                    ..Default::default()
                })
            } else {
                None
            }
        })
        .collect()
}

/// Parse `pacman -Si`/`-Qi` `Key : Value` fields (values may wrap onto
/// following indented lines).
pub fn parse_info(out: &str) -> PkgDetail {
    let mut fields: Vec<(String, String)> = Vec::new();
    for line in out.lines() {
        if line.starts_with(' ') || line.starts_with('\t') {
            if let Some(last) = fields.last_mut() {
                if !last.1.is_empty() {
                    last.1.push(' ');
                }
                last.1.push_str(line.trim());
            }
            continue;
        }
        if let Some((k, v)) = line.split_once(':') {
            fields.push((k.trim().to_string(), v.trim().to_string()));
        }
    }
    let get = |key: &str| -> String {
        fields
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.clone())
            .unwrap_or_default()
    };
    let split_list = |key: &str| -> Vec<String> {
        let v = get(key);
        if v.is_empty() || v == "None" {
            Vec::new()
        } else {
            v.split_whitespace().map(|s| s.to_string()).collect()
        }
    };
    PkgDetail {
        name: get("Name"),
        version: get("Version"),
        description: get("Description"),
        repo: get("Repository"),
        download_size: get("Download Size"),
        installed_size: get("Installed Size"),
        depends: split_list("Depends On"),
        optional_deps: split_list("Optional Deps"),
        conflicts: split_list("Conflicts With"),
        provides: split_list("Provides"),
        licenses: split_list("Licenses"),
        groups: split_list("Groups"),
        files: None,
        icon: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ss_with_wrapped_summary() {
        let out = "extra/firefox 161.0.1-1\n    Firefox web browser\n\
                   \twith a very long second line\nchaotic-aur/somepkg 1.0-1\n    A Chaotic package\n";
        let pkgs = parse_ss(out);
        assert_eq!(pkgs.len(), 2);
        assert_eq!(pkgs[0].name, "firefox");
        assert_eq!(pkgs[0].repo, "extra");
        assert_eq!(pkgs[0].version, "161.0.1-1");
        assert!(pkgs[0].summary.contains("second line"));
        assert_eq!(pkgs[1].repo, "chaotic-aur");
    }

    #[test]
    fn parses_q() {
        let pkgs = parse_q("base 3-3\nlinux-zen 7.3.7.zen1-1\n");
        assert_eq!(pkgs.len(), 2);
        assert_eq!(pkgs[1].name, "linux-zen");
        assert!(pkgs[1].installed);
    }

    #[test]
    fn parses_qu() {
        let pkgs = parse_qu("mesa 1:26.3.1-2 -> 1:26.3.1-3\n");
        assert_eq!(pkgs.len(), 1);
        assert_eq!(pkgs[0].name, "mesa");
        assert_eq!(pkgs[0].version, "1:26.3.1-3");
        assert!(parse_qu("").is_empty());
    }

    #[test]
    fn parses_desktop_icon_and_name() {
        let contents = "[Desktop Entry]\nType=Application\nName=Firefox Web Browser\n\
                        Name[de]=Firefox\nExec=firefox %u\nIcon=firefox\n";
        let (icon, name) = parse_desktop(contents);
        assert_eq!(icon.as_deref(), Some("firefox"));
        assert_eq!(name.as_deref(), Some("Firefox Web Browser"));
        let (icon2, _) = parse_desktop("[Desktop Entry]\nIcon=/usr/share/pixmaps/x.png\n");
        assert_eq!(icon2.as_deref(), Some("/usr/share/pixmaps/x.png"));
        assert_eq!(parse_desktop(""), (None, None));
    }

    #[test]
    fn parses_sizes_and_pkg_urls() {
        assert_eq!(parse_size_bytes("80.00 KiB"), 81920);
        assert_eq!(parse_size_bytes("1.50 MiB"), 1572864);
        assert_eq!(parse_size_bytes("Unknown"), u64::MAX);
        let sp = "file:///var/cache/pacman/pkg/foot-terminfo-1.28-1-any.pkg.tar.zst\n\
                  https://mirror.example/foot-1.28.0-2-x86_64.pkg.tar.zst\n";
        assert_eq!(
            pkg_url_from_sp(sp, "foot").as_deref(),
            Some("https://mirror.example/foot-1.28.0-2-x86_64.pkg.tar.zst")
        );
    }

    #[test]
    fn finds_icon_member_prefers_svg_hicolor() {
        let files = vec![
            "usr/share/applications/loupe.desktop".to_string(),
            "usr/share/icons/hicolor/16x16/apps/loupe.png".to_string(),
            "usr/share/icons/hicolor/scalable/apps/loupe.svg".to_string(),
            "usr/share/icons/hicolor/scalable/apps/other.svg".to_string(),
        ];
        assert_eq!(
            find_icon_member(&files, &["loupe"]).as_deref(),
            Some("usr/share/icons/hicolor/scalable/apps/loupe.svg")
        );
        assert_eq!(desktop_stems(&files), vec!["loupe"]);
    }

    #[test]
    fn parses_info_fields() {
        let out = "Repository      : extra\nName            : firefox\n\
                   Version         : 161.0.1-1\nDescription     : Firefox web browser\n\
                   Groups          : None\nLicenses        : MPL-2.0\n\
                   Depends On      : gtk3  nss\nOptional Deps     : libnotify\n\
                   Download Size     : 80.00 MiB\nInstalled Size  : 200.00 MiB\n";
        let d = parse_info(out);
        assert_eq!(d.name, "firefox");
        assert_eq!(d.repo, "extra");
        assert_eq!(d.depends, vec!["gtk3", "nss"]);
        assert_eq!(d.optional_deps, vec!["libnotify"]);
        assert!(d.groups.is_empty());
        assert_eq!(d.download_size, "80.00 MiB");
    }

    #[test]
    fn parses_uid_status() {
        assert_eq!(parse_uid_status("Name:\tnugget\nUid:\t1000\t1000\t1000\t1000\n"), Some(1000));
        assert_eq!(parse_uid_status("Uid:\t0\t0\t0\t0\n"), Some(0));
        assert_eq!(parse_uid_status("no uid here\n"), None);
    }

    #[test]
    fn parses_aur_rpc() {
        let out = r#"{"resultcount":1,"results":[{"Name":"ponysay","Version":"3.0.3-2","Description":"Pony printer","NumVotes":42}]}"#;
        let pkgs = parse_aur_rpc(out);
        assert_eq!(pkgs.len(), 1);
        assert_eq!(pkgs[0].name, "ponysay");
        assert_eq!(pkgs[0].version, "3.0.3-2");
        assert_eq!(pkgs[0].votes, 42);
        assert!(parse_aur_rpc("not json").is_empty());
        assert!(parse_aur_rpc(r#"{"resultcount":0,"results":[]}"#).is_empty());
    }
}
