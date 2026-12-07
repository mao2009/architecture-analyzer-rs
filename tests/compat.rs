//! Compatibility suite: cross-platform source handling and fail-closed gaps.
//!
//! Lane R2/f scope (GitHub issue #7): unicode paths, case sensitivity, CRLF
//! line endings, two-checkout determinism, `cargo package --list` for the
//! three workspace crates, and fail-open negatives (unreadable tree,
//! symlink loop) which must surface as `AA-RS-008` UNRESOLVED markers,
//! never as a clean pass.
//!
//! Black-box style on purpose: this file uses only `std` and drives the
//! real `cargo-architecture` CLI plus `cargo` itself, so it also runs with
//! `rustc --test` outside of a Cargo target graph:
//!
//! ```sh
//! COMPAT_REPO_ROOT=$PWD rustc --edition 2021 --test tests/compat.rs -o /tmp/compat && /tmp/compat
//! ```
//!
//! Fixture workspaces under `tests/fixtures/{unicode-path,case-sensitive,
//! deep-nesting}` are lockfile-free by repo convention
//! (`tests/fixtures/**/Cargo.lock` in `.gitignore`) and are copied to a
//! temp dir before every run so the committed fixtures are never mutated. CRLF
//! variants are generated at test time (byte conversion) so git line-ending
//! normalization cannot silently erase the coverage.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

fn repo_root() -> PathBuf {
    if let Some(root) = option_env!("COMPAT_REPO_ROOT") {
        return PathBuf::from(root);
    }
    if let Ok(root) = std::env::var("COMPAT_REPO_ROOT") {
        if !root.is_empty() {
            return PathBuf::from(root);
        }
    }
    // Fallback: walk up from the current directory to the workspace marker.
    let mut dir = std::env::current_dir().expect("compat: current dir is readable");
    loop {
        if dir.join("architecture.contract.json").exists()
            && dir.join("tests").join("fixtures").is_dir()
        {
            return dir;
        }
        if !dir.pop() {
            panic!("compat: cannot locate repository root (set COMPAT_REPO_ROOT)");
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
            .map_err(|error| format!("compat: cannot run `cargo build`: {error}"))?;
        if !status.success() {
            return Err("compat: `cargo build -p cargo-architecture` failed".to_string());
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
            Err(format!(
                "compat: built binary missing at {}",
                path.display()
            ))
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
    ];
    args.extend(extra.iter().map(|item| item.to_string()));
    let output = Command::new(binary())
        .args(&args)
        .output()
        .expect("compat: CLI binary runs");
    (
        output.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

fn unique_temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "aa-compat-{}-{}-{}",
        tag,
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("compat: system clock")
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).expect("compat: temp dir is writable");
    dir
}

fn copy_dir(src: &Path, dst: &Path) {
    std::fs::create_dir_all(dst).expect("compat: copy destination is writable");
    for entry in std::fs::read_dir(src).expect("compat: fixture is readable") {
        let entry = entry.expect("compat: fixture entries are readable");
        let target = dst.join(entry.file_name());
        let kind = entry.file_type().expect("compat: file type is readable");
        if kind.is_dir() {
            copy_dir(&entry.path(), &target);
        } else if kind.is_file() {
            std::fs::copy(entry.path(), &target).expect("compat: file copy works");
        }
        // Symlinks are never committed in fixtures; anything else is ignored.
    }
}

fn stage_fixture(name: &str, tag: &str) -> (PathBuf, PathBuf, PathBuf) {
    let dir = unique_temp_dir(tag);
    copy_dir(&repo_root().join("tests").join("fixtures").join(name), &dir);
    let manifest = dir.join("Cargo.toml");
    let contract = dir.join("architecture.contract.json");
    assert!(manifest.is_file(), "compat: staged fixture has a manifest");
    assert!(contract.is_file(), "compat: staged fixture has a contract");
    (dir, manifest, contract)
}

fn to_crlf_tree(root: &Path) {
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).expect("compat: tree is readable") {
            let entry = entry.expect("compat: entries are readable");
            let path = entry.path();
            if entry
                .file_type()
                .expect("compat: kind is readable")
                .is_dir()
            {
                stack.push(path);
            } else if path.extension().map(|ext| ext == "rs").unwrap_or(false) {
                let bytes = std::fs::read(&path).expect("compat: source is readable");
                let text = String::from_utf8(bytes).expect("compat: fixture is UTF-8");
                let converted = text.replace('\n', "\r\n");
                std::fs::write(&path, converted).expect("compat: CRLF write works");
            }
        }
    }
}

fn scaffold_minimal_workspace(dir: &Path, members: &[&str], contract_json: &str) {
    let mut workspace = "[workspace]\nresolver = \"2\"\nmembers = [".to_string();
    for (index, member) in members.iter().enumerate() {
        if index > 0 {
            workspace.push_str(", ");
        }
        workspace.push_str(&format!("\"crates/{member}\""));
    }
    workspace.push_str("]\n");
    std::fs::write(dir.join("Cargo.toml"), workspace).expect("compat: manifest write works");
    std::fs::write(dir.join("architecture.contract.json"), contract_json)
        .expect("compat: contract write works");
    for member in members {
        let src = dir.join("crates").join(member).join("src");
        std::fs::create_dir_all(&src).expect("compat: crate dir is writable");
        let manifest =
            format!("[package]\nname = \"{member}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n");
        std::fs::write(dir.join("crates").join(member).join("Cargo.toml"), manifest)
            .expect("compat: crate manifest write works");
    }
}

/// Best-effort privilege probe: a process that can still read a `0o000` file
/// (e.g. root) must skip permission-gated negatives instead of asserting a
/// denial that the kernel will not enforce.
#[cfg(unix)]
fn can_read_despite_denied_permissions() -> bool {
    use std::os::unix::fs::PermissionsExt;
    let dir = unique_temp_dir("perm-probe");
    let probe = dir.join("probe.txt");
    std::fs::write(&probe, b"secret").expect("compat: probe write works");
    let mut permissions = std::fs::metadata(&probe)
        .expect("compat: probe metadata works")
        .permissions();
    permissions.set_mode(0o000);
    std::fs::set_permissions(&probe, permissions).expect("compat: chmod works");
    let readable = std::fs::read(&probe).is_ok();
    let mut permissions = std::fs::metadata(&probe)
        .expect("compat: probe metadata works")
        .permissions();
    permissions.set_mode(0o644);
    std::fs::set_permissions(&probe, permissions).ok();
    std::fs::remove_dir_all(&dir).ok();
    readable
}

#[test]
fn unicode_path_is_analyzed_end_to_end() {
    let (_dir, manifest, contract) = stage_fixture("unicode-path", "unicode");
    let (code, stdout, _) = run_cli(&manifest, &contract, &["--format", "json"]);
    assert_eq!(
        code, 1,
        "banned API in the unicode file must fail the check: {stdout}"
    );
    assert!(
        stdout.contains("AA-RS-003"),
        "banned-API finding expected: {stdout}"
    );
    // The file name must survive discovery, parsing, and reporting byte-
    // intact (serde_json emits raw UTF-8, so the literal name must appear).
    assert!(
        stdout.contains("caf\u{00e9}.rs"),
        "unicode file path must be reported intact: {stdout}"
    );
}

#[test]
fn module_case_is_preserved_exactly() {
    let (_dir, manifest, contract) = stage_fixture("case-sensitive", "case");
    let (code, stdout, _) = run_cli(&manifest, &contract, &["--format", "json"]);
    assert_eq!(code, 1, "feature -> base use must fail the check: {stdout}");
    assert!(
        stdout.contains("AA-RS-002"),
        "module-dependency finding expected: {stdout}"
    );
    assert!(
        stdout.contains("FeatureBox"),
        "exact-case module expected: {stdout}"
    );
    assert!(
        stdout.contains("BaseApi"),
        "exact-case module expected: {stdout}"
    );
    assert!(
        stdout.contains("FeatureBox.rs"),
        "emitted file path must keep its exact case: {stdout}"
    );
    // A case-folding engine would classify `featurebox`/`baseapi` against the
    // exact-case layer patterns and report AA-RS-004 instead of AA-RS-002.
    assert!(
        !stdout.contains("AA-RS-004"),
        "no unclassified modules expected: {stdout}"
    );
}

#[test]
fn crlf_sources_match_lf_sources() {
    let (_lf_dir, lf_manifest, lf_contract) = stage_fixture("deep-nesting", "crlf-lf");
    let (lf_code, lf_out, _) = run_cli(&lf_manifest, &lf_contract, &["--format", "json"]);
    let crlf_dir = unique_temp_dir("crlf-crlf");
    copy_dir(
        &repo_root()
            .join("tests")
            .join("fixtures")
            .join("deep-nesting"),
        &crlf_dir,
    );
    to_crlf_tree(&crlf_dir);
    let (crlf_code, crlf_out, _) = run_cli(
        &crlf_dir.join("Cargo.toml"),
        &crlf_dir.join("architecture.contract.json"),
        &["--format", "json"],
    );
    assert_eq!(lf_code, crlf_code, "CRLF must not change the verdict");
    assert_eq!(lf_out, crlf_out, "CRLF must not change any diagnostic byte");
    assert!(
        lf_out.contains("AA-RS-003"),
        "deep finding expected: {lf_out}"
    );
}

#[test]
fn deep_nesting_is_analyzed_to_the_leaf() {
    let (_dir, manifest, contract) = stage_fixture("deep-nesting", "deep");
    let (code, stdout, _) = run_cli(&manifest, &contract, &["--format", "json"]);
    assert_eq!(code, 1, "banned API at depth must fail the check: {stdout}");
    assert!(
        stdout.contains("AA-RS-003"),
        "banned-API finding expected: {stdout}"
    );
    assert!(
        stdout.contains("a/b/c/d/e/leaf.rs"),
        "leaf path through 5 levels must be reported: {stdout}"
    );
}

#[test]
fn two_checkouts_are_byte_identical() {
    let (first_dir, first_manifest, first_contract) =
        stage_fixture("deep-nesting", "checkout-first");
    let (second_dir, second_manifest, second_contract) =
        stage_fixture("deep-nesting", "checkout-second");
    let (first_code, first_out, _) =
        run_cli(&first_manifest, &first_contract, &["--format", "json"]);
    let (second_code, second_out, _) =
        run_cli(&second_manifest, &second_contract, &["--format", "json"]);
    assert_eq!(
        first_code, second_code,
        "verdict must not depend on checkout path"
    );
    assert_eq!(
        first_out, second_out,
        "diagnostics must be byte-identical across checkouts"
    );
    // No absolute checkout path may leak into machine-readable output.
    assert!(
        !first_out.contains(first_dir.to_string_lossy().as_ref()),
        "absolute checkout path leaked: {first_out}"
    );
    assert!(
        !first_out.contains(second_dir.to_string_lossy().as_ref()),
        "absolute checkout path leaked: {first_out}"
    );
    let temp_dir = std::env::temp_dir().to_string_lossy().into_owned();
    assert!(
        !first_out.contains(temp_dir.as_str()),
        "temp-dir path leaked: {first_out}"
    );
}

#[cfg(unix)]
#[test]
fn unreadable_tree_is_unresolved_never_clean() {
    use std::os::unix::fs::PermissionsExt;
    if can_read_despite_denied_permissions() {
        eprintln!("compat: skipping permission negative (process reads through 0o000)");
        return;
    }
    let dir = unique_temp_dir("unreadable");
    scaffold_minimal_workspace(
        &dir,
        &["fx_closed"],
        r#"{
  "schema_version": 1,
  "layers": [{ "name": "app", "crates": ["fx_closed"] }],
  "rules": { "allow": [], "unsafe_policy": { "mode": "deny" } },
  "unclassified": { "mode": "deny" }
}"#,
    );
    let src = dir.join("crates").join("fx_closed").join("src");
    std::fs::write(src.join("lib.rs"), b"pub fn f() -> u32 { 1 }\n")
        .expect("compat: lib.rs write works");
    let locked = src.join("locked");
    std::fs::create_dir_all(&locked).expect("compat: locked dir works");
    std::fs::write(locked.join("hidden.rs"), b"pub fn h() -> u32 { 2 }\n")
        .expect("compat: hidden.rs write works");
    let mut permissions = std::fs::metadata(&locked)
        .expect("compat: metadata works")
        .permissions();
    permissions.set_mode(0o000);
    std::fs::set_permissions(&locked, permissions).expect("compat: chmod works");

    let manifest = dir.join("Cargo.toml");
    let contract = dir.join("architecture.contract.json");
    let (code, stdout, _) = run_cli(&manifest, &contract, &["--format", "json"]);
    let (strict_code, strict_out, _) =
        run_cli(&manifest, &contract, &["--format", "json", "--strict"]);

    let mut permissions = std::fs::metadata(&locked)
        .expect("compat: metadata works")
        .permissions();
    permissions.set_mode(0o755);
    std::fs::set_permissions(&locked, permissions).ok();
    std::fs::remove_dir_all(&dir).ok();

    assert!(
        stdout.contains("AA-RS-008"),
        "gap must be flagged: {stdout}"
    );
    assert!(
        stdout.contains("walk-error"),
        "walk failure reason expected: {stdout}"
    );
    assert_eq!(code, 0, "gap is a warning by default: {stdout}");
    assert_eq!(strict_code, 2, "strict mode must fail closed: {strict_out}");
    assert!(
        strict_out.contains("AA-RS-008"),
        "gap must be an error in strict: {strict_out}"
    );
}

#[cfg(unix)]
#[test]
fn symlink_loop_is_unresolved_never_clean() {
    let dir = unique_temp_dir("symlink");
    scaffold_minimal_workspace(
        &dir,
        &["fx_link"],
        r#"{
  "schema_version": 1,
  "layers": [{ "name": "app", "crates": ["fx_link"] }],
  "rules": { "allow": [], "unsafe_policy": { "mode": "deny" } },
  "unclassified": { "mode": "deny" }
}"#,
    );
    let src = dir.join("crates").join("fx_link").join("src");
    std::fs::write(src.join("lib.rs"), b"pub fn f() -> u32 { 1 }\n")
        .expect("compat: lib.rs write works");
    std::os::unix::fs::symlink(".", src.join("loop.rs")).expect("compat: symlink works");
    std::os::unix::fs::symlink("lib.rs", src.join("alias.rs")).expect("compat: symlink works");

    let manifest = dir.join("Cargo.toml");
    let contract = dir.join("architecture.contract.json");
    let (code, stdout, _) = run_cli(&manifest, &contract, &["--format", "json"]);
    std::fs::remove_dir_all(&dir).ok();

    assert_eq!(code, 0, "skipped symlinks warn but do not fail: {stdout}");
    assert!(
        stdout.contains("AA-RS-008"),
        "gap must be flagged: {stdout}"
    );
    assert!(
        stdout.contains("symlink-skipped"),
        "symlink reason expected: {stdout}"
    );
}

#[test]
fn cargo_package_lists_all_crates() {
    for package in [
        "architecture-contract",
        "architecture-analyzer",
        "cargo-architecture",
    ] {
        let output = Command::new("cargo")
            .args(["package", "--list", "-p", package])
            .current_dir(repo_root())
            .output()
            .expect("compat: `cargo package --list` runs");
        let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
        let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
        assert!(
            output.status.success(),
            "compat: `cargo package --list -p {package}` failed: {stderr}"
        );
        assert!(
            stdout.contains("Cargo.toml"),
            "manifest must be packaged for {package}"
        );
    }
    // Manual snapshot (2026-12-07, rustc 1.100.1 / cargo 1.100.1):
    // `cargo publish --dry-run` verdicts (needs no upload) are recorded in
    // docs/compatibility.md: `architecture-contract` passes; the analyzer and
    // CLI crates fail because their path dependencies carry no `version`
    // requirement. That manifest decision belongs to another lane.
}
