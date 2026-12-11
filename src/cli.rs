//! `nugget` command-line interface (blueprint §6.2/§6.5, Phase 1).
//!
//! Thin terminal frontend over `backend` (which delegates every
//! transaction to pacman/libalpm). Read-only operations never escalate.
//! Mutating operations escalate once (sudo) and run interactively —
//! pacman questions are answered by the user, never auto-answered
//! (§6.3.5) — and install/upgrade always perform a full-system upgrade
//! in the same transaction (no partial upgrades, §6.3.4).
//!
//! AUR flow (§6.2): fetch the PKGBUILD repo into
//! `~/.cache/nugget/aur/<pkg>/`, SHOW it (plus `*.install`) for review
//! and log its sha256 + git HEAD, require confirmation (unless the
//! explicit `--no-review` flag is given), build in a clean chroot via
//! devtools (`extra-x86_64-build`), never as root, then install the
//! built package with pacman after a full `-Syu`.

use crate::backend;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;

const USAGE: &str = "usage: nugget <command> [options] [targets...]

commands:
  sync                 refresh sync databases (pacman -Sy)
  upgrade              full system upgrade (pacman -Syu)
  install <pkg...>     full upgrade + install repo packages (pacman -Syu --needed)
  remove <pkg...>      remove packages with deps (pacman -Rns)
  search [-a|--aur] <term>   search repos (and the AUR index with -a)
  info <pkg>           show repo/local package details (pacman -Si/-Qi)
  files <pkg>          files owned by an installed package (pacman -Ql),
                       or by a repo package (pacman -Fl, needs files DB)
  foreign              list non-repo (foreign/AUR) packages (pacman -Qqm)
  aur <pkg>            fetch + REVIEW + clean-chroot build + install from AUR
  aur --show <pkg>     fetch + display PKGBUILD/install scripts only (no build)
  aur --no-review <pkg>  skip the review prompt (hash is still shown + logged)
  clean                prune the package cache (pacman -Sc)
  version              frontend + pacman versions

With no arguments, the Nugget Software GUI starts instead.
Mutating commands escalate once via sudo and prompt interactively;
exit codes mirror the underlying pacman/devtools outcome.
AUR builds refuse to run as root and require devtools
(`sudo pacman -S devtools`, shipped in the GreenNugget image).";

fn live(spec: &[&str]) -> i32 {
    let args: Vec<String> = spec.iter().map(|s| s.to_string()).collect();
    backend::run_live(&args, true)
}

fn capture(args: &[&str], cwd: Option<&Path>) -> (i32, String) {
    let mut c = Command::new(args[0]);
    c.args(&args[1..]).stdin(std::process::Stdio::null());
    if let Some(d) = cwd {
        c.current_dir(d);
    }
    match c.output() {
        Ok(o) => (
            o.status.code().unwrap_or(1),
            String::from_utf8_lossy(&o.stdout).into_owned(),
        ),
        Err(e) => {
            eprintln!("nugget: failed to run {}: {e}", args[0]);
            (1, String::new())
        }
    }
}

fn status(args: &[&str], cwd: Option<&Path>) -> i32 {
    let mut c = Command::new(args[0]);
    c.args(&args[1..]);
    if let Some(d) = cwd {
        c.current_dir(d);
    }
    match c.status() {
        Ok(s) => s.code().unwrap_or(1),
        Err(e) => {
            eprintln!("nugget: failed to run {}: {e}", args[0]);
            1
        }
    }
}

fn usage_err(msg: &str) -> i32 {
    eprintln!("nugget: {msg}\n\n{USAGE}");
    2
}

pub fn run(args: Vec<String>) -> i32 {
    // Behave like a normal Unix CLI under pipes (`nugget foreign | head`):
    // restore default SIGPIPE instead of panicking on EPIPE.
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_DFL);
    }
    if args.is_empty() {
        eprintln!("{USAGE}");
        return 2;
    }
    let (cmd, rest): (&str, &[String]) = (args[0].as_str(), &args[1..]);
    match cmd {
        "-h" | "--help" | "help" => {
            println!("{USAGE}");
            0
        }
        "--gui" => {
            crate::ui::run();
            0
        }
        "sync" => live(&["pacman", "-Sy"]),
        "upgrade" => live(&["pacman", "-Syu"]),
        "install" => {
            if rest.is_empty() {
                return usage_err("install needs at least one package");
            }
            let mut spec: Vec<&str> = vec!["pacman", "-Syu", "--needed"];
            spec.extend(rest.iter().map(|s| s.as_str()));
            live(&spec)
        }
        "remove" => {
            if rest.is_empty() {
                return usage_err("remove needs at least one package");
            }
            let mut spec: Vec<&str> = vec!["pacman", "-Rns"];
            spec.extend(rest.iter().map(|s| s.as_str()));
            live(&spec)
        }
        "search" => cmd_search(rest),
        "info" => match rest.first() {
            None => usage_err("info needs a package name"),
            Some(name) => cmd_info(name),
        },
        "files" => match rest.first() {
            None => usage_err("files needs a package name"),
            Some(name) => cmd_files(name),
        },
        "foreign" => {
            for p in backend::foreign_packages() {
                println!("{p}");
            }
            0
        }
        "clean" => live(&["pacman", "-Sc"]),
        "version" => {
            println!("nugget {} (GreenNugget frontend over pacman/libalpm)", env!("CARGO_PKG_VERSION"));
            println!("{}", backend::pacman_version());
            0
        }
        "aur" => cmd_aur(rest),
        other => usage_err(&format!("unknown command {other:?}")),
    }
}

fn cmd_search(rest: &[String]) -> i32 {
    let with_aur = rest.iter().any(|a| a == "-a" || a == "--aur");
    let terms: Vec<&str> = rest.iter().map(|s| s.as_str()).filter(|a| *a != "-a" && *a != "--aur").collect();
    if terms.is_empty() {
        return usage_err("search needs a term");
    }
    let term = terms.join(" ");
    match backend::search_repos_lite(&term) {
        Ok(pkgs) => {
            for p in &pkgs {
                println!("{}/{} {}", p.repo, p.name, p.version);
                if !p.summary.is_empty() {
                    println!("    {}", p.summary);
                }
            }
            if pkgs.is_empty() {
                println!("no repo packages matched {term:?}");
            }
        }
        Err(e) => {
            eprintln!("nugget: {e}");
            return 1;
        }
    }
    if with_aur {
        match backend::aur_search(&term) {
            Ok(pkgs) => {
                println!("aur (AUR):");
                for p in &pkgs {
                    println!("aur/{} {} ({} votes)", p.name, p.version, p.votes);
                    if !p.description.is_empty() {
                        println!("    {}", p.description);
                    }
                }
                if pkgs.is_empty() {
                    println!("    no AUR packages matched {term:?}");
                }
            }
            Err(e) => {
                eprintln!("nugget: AUR search failed: {e}");
                return 1;
            }
        }
    }
    0
}

fn cmd_info(name: &str) -> i32 {
    match backend::detail_lite(name) {
        Ok(d) => {
            let repo = if d.repo.is_empty() { "local".to_string() } else { d.repo.clone() };
            println!("Repository  : {repo}");
            println!("Name        : {}", d.name);
            println!("Version     : {}", d.version);
            if !d.description.is_empty() {
                println!("Description : {}", d.description);
            }
            if !d.licenses.is_empty() {
                println!("Licenses    : {}", d.licenses.join("  "));
            }
            if !d.download_size.is_empty() {
                println!("Download    : {}", d.download_size);
            }
            if !d.installed_size.is_empty() {
                println!("Installed   : {}", d.installed_size);
            }
            if let Some(n) = d.files {
                println!("Files       : {n} (installed)");
            }
            if !d.depends.is_empty() {
                println!("Depends On  : {}", d.depends.join("  "));
            }
            if !d.optional_deps.is_empty() {
                println!("Optional    : {}", d.optional_deps.join("  "));
            }
            if !d.conflicts.is_empty() {
                println!("Conflicts   : {}", d.conflicts.join("  "));
            }
            if !d.provides.is_empty() {
                println!("Provides    : {}", d.provides.join("  "));
            }
            0
        }
        Err(e) => {
            eprintln!("nugget: {e}");
            1
        }
    }
}

fn cmd_files(name: &str) -> i32 {
    match backend::owned_files(name) {
        Ok(out) => {
            print!("{out}");
            if !out.ends_with('\n') {
                println!();
            }
            0
        }
        Err(_) => {
            if backend::files_db_present() {
                match backend::repo_owning_files(name) {
                    Ok(out) => {
                        print!("{out}");
                        0
                    }
                    Err(e) => {
                        eprintln!("nugget: {e}");
                        1
                    }
                }
            } else {
                eprintln!(
                    "nugget: {name} is not installed, and no pacman files DB is synced.\n\
                     Install it first, or sync the files DB (`sudo pacman -Fy`) and retry."
                );
                1
            }
        }
    }
}

// ---------------------------------------------------------------------------
// AUR flow
// ---------------------------------------------------------------------------

/// AUR package names: lowercase alnum + `@._+-`, no leading dot/dash,
/// no `..` (they become a path component under the cache dir).
pub fn valid_aur_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && !name.starts_with('.')
        && !name.starts_with('-')
        && !name.contains("..")
        && name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '@' | '.' | '_' | '+' | '-'))
}

/// Top-level regular files of a cloned AUR repo, sorted by name.
pub fn collect_review_files(dir: &Path) -> Vec<PathBuf> {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut files: Vec<PathBuf> = rd
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_file())
        .collect();
    files.sort();
    files
}

fn sha256_of(path: &Path) -> Result<String, String> {
    let (code, out) = capture(&["sha256sum", &path.to_string_lossy()], None);
    if code != 0 {
        return Err(format!("sha256sum failed for {}", path.display()));
    }
    let h = out.split_whitespace().next().unwrap_or("").to_string();
    if h.len() == 64 && h.chars().all(|c| c.is_ascii_hexdigit()) {
        Ok(h)
    } else {
        Err(format!("unexpected sha256sum output for {}: {out:?}", path.display()))
    }
}

fn log_review(dir: &Path, pkg: &str, head: &str, hash: &str, mode: &str) {
    let (_, ts) = capture(&["date", "-u", "+%Y-%m-%dT%H:%M:%SZ"], None);
    let ts = ts.trim().to_string();
    let line = format!("{ts} pkg={pkg} head={head} pkgbuild_sha256={hash} mode={mode}\n");
    let log = dir.join("review.log");
    let _ = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log)
        .and_then(|mut f| f.write_all(line.as_bytes()));
}

fn cmd_aur(rest: &[String]) -> i32 {
    // §6.3.1: never build AUR packages as root.
    if backend::is_root() {
        eprintln!("nugget: refusing to build from the AUR as root (§6.3.1). Re-run as a regular user.");
        return 1;
    }
    let mut show_only = false;
    let mut no_review = false;
    let mut names: Vec<&str> = Vec::new();
    for a in rest {
        match a.as_str() {
            "--show" => show_only = true,
            "--no-review" => no_review = true,
            _ => names.push(a.as_str()),
        }
    }
    if names.len() != 1 {
        return usage_err("aur needs exactly one package name");
    }
    let pkg = names[0];
    if !valid_aur_name(pkg) {
        eprintln!("nugget: {pkg:?} is not a valid AUR package name");
        return 2;
    }
    aur_flow(pkg, show_only, no_review)
}

fn aur_flow(pkg: &str, show_only: bool, no_review: bool) -> i32 {
    let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".into());
    let cache = PathBuf::from(&home).join(".cache/nugget/aur");
    let dir = cache.join(pkg);
    if let Err(e) = std::fs::create_dir_all(&cache) {
        eprintln!("nugget: cannot create {}: {e}", cache.display());
        return 1;
    }
    // Best-effort AUR metadata header (the git clone below is authoritative).
    if let Ok(Some(info)) = backend::aur_info(pkg) {
        println!("AUR: {} {} — {} votes", info.name, info.version, info.votes);
        if !info.description.is_empty() {
            println!("     {}", info.description);
        }
    }
    // Fetch (clone or fast-forward pull).
    let code = if dir.join(".git").exists() {
        status(&["git", "-C", &dir.to_string_lossy(), "pull", "--ff-only"], None)
    } else {
        let _ = std::fs::remove_dir_all(&dir);
        status(
            &["git", "clone", "--depth", "1", &format!("https://aur.archlinux.org/{pkg}.git"), &dir.to_string_lossy()],
            None,
        )
    };
    if code != 0 {
        eprintln!("nugget: fetching {pkg} from the AUR failed (git exit {code})");
        return code;
    }
    let pkgbuild = dir.join("PKGBUILD");
    if !pkgbuild.exists() {
        eprintln!("nugget: {} has no PKGBUILD — not a valid AUR package?", pkg);
        return 1;
    }
    let hash = match sha256_of(&pkgbuild) {
        Ok(h) => h,
        Err(e) => {
            eprintln!("nugget: {e}");
            return 1;
        }
    };
    let (_, head) = capture(&["git", "-C", &dir.to_string_lossy(), "rev-parse", "HEAD"], None);
    let head = head.trim().to_string();

    // Review display: PKGBUILD + *.install in full, everything else listed.
    println!("── AUR package: {pkg}  (git {head}) ──");
    println!("── PKGBUILD  sha256: {hash} ──");
    match std::fs::read_to_string(&pkgbuild) {
        Ok(c) => print!("{c}{}", if c.ends_with('\n') { "" } else { "\n" }),
        Err(e) => {
            eprintln!("nugget: cannot read PKGBUILD: {e}");
            return 1;
        }
    }
    let files = collect_review_files(&dir);
    let mut listed: Vec<String> = Vec::new();
    for f in &files {
        let name = f.file_name().unwrap_or_default().to_string_lossy().into_owned();
        if name == "PKGBUILD" || name == "review.log" {
            continue;
        }
        if name.ends_with(".install") {
            println!("── {name} ──");
            if let Ok(c) = std::fs::read_to_string(f) {
                print!("{c}{}", if c.ends_with('\n') { "" } else { "\n" });
            }
        } else {
            let size = std::fs::metadata(f).map(|m| m.len()).unwrap_or(0);
            listed.push(format!("{name} ({size} bytes)"));
        }
    }
    if !listed.is_empty() {
        println!("── also in repo (not shown): {} ──", listed.join(", "));
    }
    println!("Reviewed PKGBUILD sha256: {hash} (git {head})");

    if show_only {
        log_review(&dir, pkg, &head, &hash, "show");
        return 0;
    }
    if no_review {
        eprintln!("nugget: --no-review given; hash above is logged, building without a prompt.");
        log_review(&dir, pkg, &head, &hash, "no-review");
    } else {
        log_review(&dir, pkg, &head, &hash, "review");
        eprint!("\nBuild in a clean chroot and install '{pkg}'? [y/N] ");
        let _ = std::io::stderr().flush();
        let mut line = String::new();
        if std::io::stdin().read_line(&mut line).is_err() {
            return 1;
        }
        match line.trim().to_ascii_lowercase().as_str() {
            "y" | "yes" => {}
            _ => {
                println!("Aborted — nothing was built.");
                return 2;
            }
        }
    }

    // Clean-chroot build via devtools (§6.2 step 3). No host makepkg fallback.
    println!("Building {pkg} in a clean chroot (extra-x86_64-build)…");
    let build = Command::new("extra-x86_64-build").current_dir(&dir).status();
    match build {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            eprintln!(
                "nugget: devtools not found (`extra-x86_64-build`).\n\
                 Install it: sudo pacman -S devtools  (shipped in the GreenNugget image)"
            );
            return 1;
        }
        Err(e) => {
            eprintln!("nugget: failed to run extra-x86_64-build: {e}");
            return 1;
        }
        Ok(s) if !s.success() => {
            eprintln!("nugget: build failed (exit {})", s.code().unwrap_or(1));
            return s.code().unwrap_or(1);
        }
        Ok(_) => {}
    }

    // Newest built package in the clone dir.
    let mut best: Option<(std::time::SystemTime, PathBuf)> = None;
    if let Ok(rd) = std::fs::read_dir(&dir) {
        for e in rd.flatten() {
            let p = e.path();
            let n = p.file_name().unwrap_or_default().to_string_lossy();
            if n.ends_with(".pkg.tar.zst") || n.ends_with(".pkg.tar.xz") || n.ends_with(".pkg.tar.gz") {
                if let Ok(m) = e.metadata().and_then(|m| m.modified()) {
                    if best.as_ref().map_or(true, |(t, _)| m > *t) {
                        best = Some((m, p));
                    }
                }
            }
        }
    }
    let built = match best {
        Some((_, p)) => p,
        None => {
            eprintln!("nugget: build reported success but no .pkg.tar.* was produced in {}", dir.display());
            return 1;
        }
    };
    // §6.3.4: full upgrade first, then install the built package.
    println!("Built {} — running full upgrade, then installing…", built.display());
    let code = live(&["pacman", "-Syu"]);
    if code != 0 {
        return code;
    }
    live(&["pacman", "-U", &built.to_string_lossy()])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aur_names_validated() {
        assert!(valid_aur_name("firefox"));
        assert!(valid_aur_name("python-foo@bar"));
        assert!(valid_aur_name("lib32-foo+bar"));
        assert!(!valid_aur_name(""));
        assert!(!valid_aur_name("../etc/passwd"));
        assert!(!valid_aur_name("a/b"));
        assert!(!valid_aur_name("UPPER"));
        assert!(!valid_aur_name("-foo"));
        assert!(!valid_aur_name(".foo"));
        assert!(!valid_aur_name("a..b"));
    }

    #[test]
    fn collects_review_files_sorted() {
        let dir = std::env::temp_dir().join(format!("nugget-cli-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        std::fs::write(dir.join("PKGBUILD"), "pkgname=x\n").unwrap();
        std::fs::write(dir.join("x.install"), "post_install() { :; }\n").unwrap();
        std::fs::write(dir.join("sub/nested.txt"), "nested\n").unwrap();
        let files = collect_review_files(&dir);
        let names: Vec<String> = files.iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect();
        assert_eq!(names, vec!["PKGBUILD".to_string(), "x.install".to_string()]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
