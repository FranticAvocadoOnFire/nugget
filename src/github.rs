//! GitHub search/clone/build support for Nugget Software.
//!
//! Safety model (non-negotiable): nothing obtained from GitHub is ever
//! executed automatically. Clone only fetches code; Build runs the
//! detected build command only after the UI shows a confirmation
//! dialog naming the exact command; Cargo installs target
//! `~/.local/bin` (user-local, no root, no system paths). Repository
//! install scripts are never run on the user's behalf.
//!
//! Search uses the GitHub REST API (`/search/repositories`) via `curl`
//! (already in the base image). Unauthenticated search is rate-limited
//! (~10 req/min); set `GITHUB_TOKEN` in the environment for higher
//! limits. The token is passed as a header argument and never logged.

use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Clone, Debug, Default)]
pub struct GhRepo {
    pub full_name: String, // "owner/repo"
    pub owner: String,
    pub name: String,
    pub description: String,
    pub html_url: String,
    pub clone_url: String,
    pub default_branch: String,
    pub stars: u64,
    pub forks: u64,
    pub language: String,
    pub license: String,
    pub updated_at: String, // YYYY-MM-DD...
    pub archived: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct BuildPlan {
    /// "cargo" | "meson" | "cmake" | "make"
    pub kind: String,
    /// Human-readable command shown in the confirmation dialog.
    pub description: String,
    /// Cargo binary name (cargo only): target/release/<name>.
    pub cargo_name: Option<String>,
}

fn percent_encode_query(q: &str) -> String {
    let mut out = String::new();
    for b in q.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// Search GitHub repositories. `query` is used verbatim as the `q`
/// parameter (GitHub query syntax like `stars:>1000 language:rust`
/// works). Empty query returns an empty list without a request.
pub fn search_repositories(query: &str) -> Result<Vec<GhRepo>, String> {
    let query = query.trim();
    if query.is_empty() {
        return Ok(Vec::new());
    }
    let url = format!(
        "https://api.github.com/search/repositories?q={}&sort=stars&order=desc&per_page=30",
        percent_encode_query(query)
    );
    let mut cmd = Command::new("curl");
    cmd.args([
        "-sS",
        "--max-time",
        "30",
        "-H",
        "Accept: application/vnd.github+json",
        "-H",
        "User-Agent: nugget-software (GreenNugget Linux)",
    ]);
    if let Ok(token) = std::env::var("GITHUB_TOKEN") {
        if !token.is_empty() {
            cmd.arg("-H").arg(format!("Authorization: Bearer {token}"));
        }
    }
    cmd.arg(&url);
    let out = cmd
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|e| format!("failed to run curl: {e}"))?;
    let body = String::from_utf8_lossy(&out.stdout).into_owned();
    let repos = parse_search_json(&body);
    if !out.status.success() && repos.is_empty() {
        // GitHub error bodies are JSON with a "message" field
        // (rate limits, validation failures).
        let msg = serde_json::from_str::<serde_json::Value>(&body)
            .ok()
            .and_then(|v| v.get("message").and_then(|m| m.as_str()).map(|s| s.to_string()));
        return Err(match msg {
            Some(m) => format!("GitHub search failed: {m}"),
            None => format!(
                "GitHub search failed (curl exit {:?}): {}",
                out.status.code(),
                String::from_utf8_lossy(&out.stderr).trim()
            ),
        });
    }
    Ok(repos)
}

/// Parse a `/search/repositories` response body. Pure; unit-tested.
pub fn parse_search_json(body: &str) -> Vec<GhRepo> {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(body) else {
        return Vec::new();
    };
    let Some(items) = v.get("items").and_then(|i| i.as_array()) else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|it| {
            let full_name = it.get("full_name")?.as_str()?.to_string();
            let (owner, name) = full_name.split_once('/')?;
            Some(GhRepo {
                owner: owner.to_string(),
                name: name.to_string(),
                full_name,
                description: it
                    .get("description")
                    .and_then(|d| d.as_str())
                    .unwrap_or("")
                    .to_string(),
                html_url: it.get("html_url").and_then(|u| u.as_str()).unwrap_or("").into(),
                clone_url: it
                    .get("clone_url")
                    .and_then(|u| u.as_str())
                    .unwrap_or("")
                    .to_string(),
                default_branch: it
                    .get("default_branch")
                    .and_then(|u| u.as_str())
                    .unwrap_or("")
                    .to_string(),
                stars: it.get("stargazers_count").and_then(|n| n.as_u64()).unwrap_or(0),
                forks: it.get("forks_count").and_then(|n| n.as_u64()).unwrap_or(0),
                language: it
                    .get("language")
                    .and_then(|l| l.as_str())
                    .unwrap_or("")
                    .to_string(),
                license: it
                    .get("license")
                    .and_then(|l| l.get("spdx_id"))
                    .and_then(|l| l.as_str())
                    .unwrap_or("")
                    .to_string(),
                updated_at: it
                    .get("updated_at")
                    .and_then(|u| u.as_str())
                    .unwrap_or("")
                    .to_string(),
                archived: it.get("archived").and_then(|a| a.as_bool()).unwrap_or(false),
            })
        })
        .collect()
}

fn sanitize_component(s: &str) -> String {
    s.chars()
        .map(|c| if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') { c } else { '_' })
        .collect()
}

/// Where a repo clones to: ~/.cache/nugget/github/<owner>__<repo>
pub fn clone_path(owner: &str, repo: &str) -> PathBuf {
    let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".into());
    PathBuf::from(home)
        .join(".cache/nugget/github")
        .join(format!("{}__{}", sanitize_component(owner), sanitize_component(repo)))
}

pub fn is_cloned(dir: &Path) -> bool {
    dir.join(".git").exists()
}

/// Extract `[package] name = "..."` from Cargo.toml contents (crude
/// line parser — good enough for the binary path, verified by tests).
pub fn cargo_name_from_toml(contents: &str) -> Option<String> {
    // Prefer an explicit [[bin]] name (package "fd-find" ships binary
    // "fd"; package "ripgrep" ships "rg"), else [package] name.
    let mut section = "";
    let mut package_name: Option<String> = None;
    for line in contents.lines() {
        let t = line.trim();
        if t.starts_with('[') {
            section = t;
            continue;
        }
        if section == "[package]" || section == "[[bin]]" {
            if let Some(rest) = t.strip_prefix("name") {
                let rest = rest.trim_start();
                if let Some(rest) = rest.strip_prefix('=') {
                    let v = rest.trim().trim_matches('"');
                    if v.is_empty() {
                        continue;
                    }
                    if section == "[[bin]]" {
                        return Some(v.to_string());
                    }
                    if package_name.is_none() {
                        package_name = Some(v.to_string());
                    }
                }
            }
        }
    }
    package_name
}

/// Locate the built binary under target/release: exact cargo_name match
/// first, otherwise the sole top-level executable file there.
pub fn find_built_binary(dir: &Path, cargo_name: Option<&str>) -> Option<PathBuf> {
    let release = dir.join("target/release");
    let mut execs: Vec<PathBuf> = Vec::new();
    for e in std::fs::read_dir(&release).ok()?.flatten() {
        let p = e.path();
        if !p.is_file() || p.extension().is_some() {
            continue;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&p).ok()?.permissions().mode();
            if mode & 0o111 == 0 {
                continue;
            }
        }
        execs.push(p);
    }
    if let Some(want) = cargo_name {
        if let Some(p) = execs.iter().find(|p| p.file_name().map_or(false, |n| n == want)) {
            return Some(p.clone());
        }
    }
    execs.sort();
    execs.into_iter().next()
}

/// Detect how to build a cloned repo. Priority: Cargo, Meson, CMake,
/// Make. `cargo` is the only kind Nugget installs (user-local binary).
pub fn detect_build_system(dir: &Path) -> Option<BuildPlan> {
    let cargo_toml = dir.join("Cargo.toml");
    if cargo_toml.exists() {
        let name = std::fs::read_to_string(&cargo_toml)
            .ok()
            .and_then(|c| cargo_name_from_toml(&c))
            .or_else(|| dir.file_name().map(|n| n.to_string_lossy().into_owned()));
        return Some(BuildPlan {
            kind: "cargo".into(),
            description: "cargo build --release".into(),
            cargo_name: name,
        });
    }
    if dir.join("meson.build").exists() {
        return Some(BuildPlan {
            kind: "meson".into(),
            description: "meson setup build && meson compile -C build".into(),
            cargo_name: None,
        });
    }
    if dir.join("CMakeLists.txt").exists() {
        return Some(BuildPlan {
            kind: "cmake".into(),
            description: "cmake -S . -B build && cmake --build build".into(),
            cargo_name: None,
        });
    }
    if dir.join("Makefile").exists() || dir.join("makefile").exists() || dir.join("GNUmakefile").exists() {
        return Some(BuildPlan {
            kind: "make".into(),
            description: "make".into(),
            cargo_name: None,
        });
    }
    None
}

/// (program, args) to install a built Meson/CMake/Make project
/// system-wide via pkexec. Cargo returns None here: its install path
/// is the user-local copy in ui.rs. NOTE: this runs the repository's
/// own install rules as root — the UI must confirm with a prominent
/// warning before calling this.
pub fn install_command(plan: &BuildPlan) -> Option<(String, Vec<String>)> {
    match plan.kind.as_str() {
        "meson" => Some((
            "pkexec".into(),
            vec!["sh".into(), "-c".into(), "meson install -C build".into()],
        )),
        "cmake" => Some((
            "pkexec".into(),
            vec!["cmake".into(), "--install".into(), "build".into()],
        )),
        "make" => Some(("pkexec".into(), vec!["make".into(), "install".into()])),
        _ => None,
    }
}

/// (program, args) to run a build plan in the repo directory.
pub fn build_command(plan: &BuildPlan) -> (String, Vec<String>) {
    match plan.kind.as_str() {
        "cargo" => ("cargo".into(), vec!["build".into(), "--release".into()]),
        "make" => ("make".into(), Vec::new()),
        _ => ("sh".into(), vec!["-c".into(), plan.description.clone()]),
    }
}

pub fn cargo_binary_path(dir: &Path, cargo_name: &str) -> PathBuf {
    dir.join("target/release").join(cargo_name)
}

pub fn local_bin_path(binary_name: &str) -> PathBuf {
    let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".into());
    PathBuf::from(home).join(".local/bin").join(binary_name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_search_json() {
        let body = r#"{"total_count":1,"items":[{
            "full_name":"felixrieseberg/macintosh.js","name":"macintosh.js",
            "description":"A virtual Macintosh in the browser","html_url":"https://github.com/felixrieseberg/macintosh.js",
            "clone_url":"https://github.com/x/y.git","default_branch":"main",
            "stargazers_count":12345,"forks_count":678,"language":"JavaScript",
            "license":{"spdx_id":"MIT"},"updated_at":"2024-01-02T03:04:05Z","archived":false
        },{
            "full_name":"a/b","name":"b","description":null,"html_url":"","clone_url":"u",
            "default_branch":"main","stargazers_count":0,"forks_count":0,"language":null,
            "license":null,"updated_at":"","archived":true
        }]}"#;
        let r = parse_search_json(body);
        assert_eq!(r.len(), 2);
        assert_eq!(r[0].owner, "felixrieseberg");
        assert_eq!(r[0].stars, 12345);
        assert_eq!(r[0].license, "MIT");
        assert_eq!(r[0].language, "JavaScript");
        assert!(r[1].description.is_empty() && r[1].archived);
        assert!(parse_search_json("not json").is_empty());
        assert!(parse_search_json("{}").is_empty());
    }

    #[test]
    fn encodes_query() {
        assert_eq!(percent_encode_query("hello world"), "hello+world");
        assert_eq!(percent_encode_query("a+b:c/d"), "a%2Bb%3Ac%2Fd");
    }

    #[test]
    fn extracts_cargo_name() {
        let toml = "[package]\nname = \"nugget\"\nversion = \"0.1.0\"\n\n[dependencies]\nname = \"wrong\"\n";
        assert_eq!(cargo_name_from_toml(toml).as_deref(), Some("nugget"));
        assert_eq!(cargo_name_from_toml("[dependencies]\nname=\"x\"\n"), None);
    }

    #[test]
    fn cargo_bin_name_beats_package_name() {
        let toml = "[package]\nname = \"fd-find\"\n\n[[bin]]\nname = \"fd\"\npath = \"src/main.rs\"\n";
        assert_eq!(cargo_name_from_toml(toml).as_deref(), Some("fd"));
    }

    #[test]
    fn install_commands_by_kind() {
        let meson = BuildPlan { kind: "meson".into(), description: String::new(), cargo_name: None };
        assert_eq!(
            install_command(&meson),
            Some(("pkexec".into(), vec!["sh".into(), "-c".into(), "meson install -C build".into()]))
        );
        let cargo = BuildPlan { kind: "cargo".into(), description: String::new(), cargo_name: None };
        assert_eq!(install_command(&cargo), None);
    }

    #[test]
    fn detects_build_systems() {
        let base = std::env::temp_dir().join("nugget-gh-test");
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        assert!(detect_build_system(&base).is_none());
        std::fs::write(base.join("Cargo.toml"), "[package]\nname = \"demo\"\n").unwrap();
        let plan = detect_build_system(&base).unwrap();
        assert_eq!(plan.kind, "cargo");
        assert_eq!(plan.cargo_name.as_deref(), Some("demo"));
        let _ = std::fs::remove_dir_all(&base);
    }
}
