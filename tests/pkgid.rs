//! PackageId-identity regression suite (R5 lane C, AA-R5-03).
//!
//! Reproduce-first on main: `pkgid-rename-lib` was fail-open (clean exit 0,
//! no findings) while the contract denies `app -> lib` and the member
//! directly depends on the lib-renamed package (`[lib] name = "real_lib"`
//! under package `real_pkg`, depended on as `real_dep`). Classification must
//! use the resolved lib name (internal ID) while display keeps the package
//! name (`to: real_pkg`, `extern_name: real_dep`) and contract spellings stay
//! unchanged; unknown mappings stay fail-closed (external, never clean).
//!
//! `pkgid-multi-version` pins no gratuitous errors: two versions of one
//! external package (same name/lib, no member) stay silent (no AA-RS-008),
//! so everyday transitive duplication never fails strict gates.
//!
//! Black-box style like `tests/oss2_repro.rs`: only `std`, drives the real
//! CLI binary, stages each fixture via a temp-dir copy. Also runs with plain
//! `rustc --test`:
//!
//! ```sh
//! PKGID_REPO_ROOT=$PWD rustc --edition 2021 --test tests/pkgid.rs -o /tmp/pkgid && /tmp/pkgid
//! ```
//!
//! Fixture workspaces are lockfile-free by repo convention
//! (`tests/fixtures/**/Cargo.lock` in `.gitignore`) and resolve offline.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

fn repo_root() -> PathBuf {
    if let Some(root) = option_env!("PKGID_REPO_ROOT") {
        return PathBuf::from(root);
    }
    if let Ok(root) = std::env::var("PKGID_REPO_ROOT") {
        if !root.is_empty() {
            return PathBuf::from(root);
        }
    }
    if let Ok(root) = std::env::var("COMPAT_REPO_ROOT") {
        if !root.is_empty() {
            return PathBuf::from(root);
        }
    }
    let mut dir = std::env::current_dir().expect("pkgid: current dir is readable");
    loop {
        if dir.join("architecture.contract.json").exists()
            && dir.join("tests").join("fixtures").is_dir()
        {
            return dir;
        }
        if !dir.pop() {
            panic!("pkgid: cannot locate repository root (set PKGID_REPO_ROOT)");
        }
    }
}

fn binary() -> PathBuf {
    static BUILT: OnceLock<Result<PathBuf, String>> = OnceLock::new();
    let result = BUILT.get_or_init(|| {
        let root = repo_root();
        let status = Command::new("cargo")
            .args(["build", "-p", "cargo-architecture"])
            .current_dir(&root)
            .status()
            .map_err(|error| format!("pkgid: cannot run `cargo build`: {error}"))?;
        if !status.success() {
            return Err("pkgid: `cargo build -p cargo-architecture` failed".to_string());
        }
        let name = if cfg!(windows) {
            "cargo-architecture.exe"
        } else {
            "cargo-architecture"
        };
        let path = root.join("target").join("debug").join(name);
        if path.is_file() {
            Ok(path)
        } else {
            Err(format!("pkgid: built binary missing at {}", path.display()))
        }
    });
    match result {
        Ok(path) => path.clone(),
        Err(error) => panic!("{error}"),
    }
}

fn run_cli(manifest: &Path, contract: &Path, extra: &[&str]) -> (i32, String, String) {
    let mut args = vec![
        "check".to_string(),
        "--manifest-path".to_string(),
        manifest.to_string_lossy().into_owned(),
        "--contract".to_string(),
        contract.to_string_lossy().into_owned(),
        "--format".to_string(),
        "json".to_string(),
    ];
    args.extend(extra.iter().map(|item| (*item).to_string()));
    let output = Command::new(binary())
        .args(&args)
        .output()
        .expect("pkgid: CLI binary runs");
    (
        output.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

fn run_graph(manifest: &Path, contract: &Path) -> (i32, String) {
    let output = Command::new(binary())
        .args([
            "graph",
            "--manifest-path",
            &manifest.to_string_lossy(),
            "--contract",
            &contract.to_string_lossy(),
            "--format",
            "json",
        ])
        .output()
        .expect("pkgid: CLI graph runs");
    (
        output.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&output.stdout).into_owned(),
    )
}

fn unique_temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "aa-pkgid-{}-{}-{}",
        tag,
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("pkgid: system clock")
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).expect("pkgid: temp dir is writable");
    dir
}

fn copy_dir(src: &Path, dst: &Path) {
    std::fs::create_dir_all(dst).expect("pkgid: copy destination is writable");
    for entry in std::fs::read_dir(src).expect("pkgid: fixture is readable") {
        let entry = entry.expect("pkgid: fixture entries are readable");
        let target = dst.join(entry.file_name());
        let kind = entry.file_type().expect("pkgid: file type is readable");
        if kind.is_dir() {
            copy_dir(&entry.path(), &target);
        } else if kind.is_file() {
            std::fs::copy(entry.path(), &target).expect("pkgid: file copy works");
        }
    }
}

fn stage_fixture(name: &str, tag: &str) -> (PathBuf, PathBuf, PathBuf) {
    let dir = unique_temp_dir(tag);
    copy_dir(&repo_root().join("tests").join("fixtures").join(name), &dir);
    let manifest = dir.join("Cargo.toml");
    let contract = dir.join("architecture.contract.json");
    assert!(manifest.is_file(), "pkgid: staged fixture has a manifest");
    assert!(contract.is_file(), "pkgid: staged fixture has a contract");
    (dir, manifest, contract)
}

/// AA-R5-03 RED (was fail-open clean on main): package `real_pkg` carries
/// lib target `real_lib`, depended on as `real_dep`; the contract denies
/// `app -> lib`. Classification must use the resolved lib (`real_lib`) so
/// AA-RS-001 fires (error, exit 1), while display keeps the package name.
#[test]
fn pkgid_lib_rename_is_classified_by_lib_not_package() {
    let (_dir, manifest, contract) = stage_fixture("pkgid-rename-lib", "rename");
    let (code, stdout, _stderr) = run_cli(&manifest, &contract, &[]);
    assert_eq!(
        code, 1,
        "renamed lib dependency must violate app->lib deny: {stdout}"
    );
    assert!(
        stdout.contains("\"rule_id\": \"AA-RS-001\""),
        "AA-RS-001 must fire for the lib-renamed edge: {stdout}"
    );
    assert!(
        stdout.contains("real_pkg") && stdout.contains("(lib)"),
        "display keeps the package name while the layer comes from the lib: {stdout}"
    );
    // Display/contract names unchanged: graph still shows the package name
    // and the rename, not the resolved lib.
    let (graph_code, graph_out) = run_graph(&manifest, &contract);
    assert_eq!(graph_code, 0, "graph exits zero: {graph_out}");
    assert!(
        graph_out.contains("\"to\": \"real_pkg\"")
            && graph_out.contains("\"extern_name\": \"real_dep\""),
        "graph display keeps package + rename: {graph_out}"
    );
}

/// No gratuitous multi-version errors: two versions of one external package
/// (same name/lib, no member involved) stay silent — no AA-RS-008 identity
/// noise — so everyday transitive duplication never fails strict gates.
#[test]
fn pkgid_multi_version_same_package_stays_silent() {
    let (_dir, manifest, contract) = stage_fixture("pkgid-multi-version", "multiver");
    let (code, stdout, _stderr) = run_cli(&manifest, &contract, &[]);
    assert_eq!(code, 0, "version-only duplication must stay clean: {stdout}");
    assert!(
        !stdout.contains("AA-RS-008"),
        "no identity noise for same-package versions: {stdout}"
    );
    let (strict_code, strict_out, _stderr) = run_cli(&manifest, &contract, &["--strict"]);
    assert_eq!(
        strict_code, 0,
        "strict must also stay clean (no fail-closed noise): {strict_out}"
    );
}

/// R4 #22 regression guard (member never hidden): same-lib sibling members
/// keep the fail-closed identity marker and both stay analyzed.
#[test]
fn pkgid_same_lib_members_stay_fail_closed() {
    let (_dir, manifest, contract) = stage_fixture("oss-repro-shadow", "shadow-pkgid");
    let (code, stdout, _stderr) = run_cli(&manifest, &contract, &[]);
    assert!(
        stdout.contains("\"rule_id\": \"AA-RS-008\""),
        "lib-name collision stays fail-closed: {stdout}"
    );
    assert!(
        stdout.contains("\"rule_id\": \"AA-RS-006\""),
        "shadowed member unsafe stays reported (never hidden): {stdout}"
    );
    let _ = code;
}
