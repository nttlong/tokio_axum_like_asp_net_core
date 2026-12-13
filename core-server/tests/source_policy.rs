use std::fs;
use std::path::{Path, PathBuf};

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

fn crate_root(name: &str) -> PathBuf {
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR"));
    match name {
        "unvs" => workspace.to_path_buf(),
        "unvs_web" => workspace.join("web"),
        "unvs_commons" => workspace.join("commons"),
        "unvs_macros" => workspace.join("macros"),
        other => workspace.join("crates").join(other),
    }
}

fn crate_sources(name: &str) -> Vec<(PathBuf, String)> {
    let mut files = Vec::new();
    rust_files(&crate_root(name).join("src"), &mut files);
    assert!(!files.is_empty(), "no sources found for {name}");
    files
        .into_iter()
        .map(|p| {
            let text = fs::read_to_string(&p).unwrap();
            (p, text)
        })
        .collect()
}

fn code_lines(text: &str) -> impl Iterator<Item = (usize, &str)> {
    text.lines()
        .enumerate()
        .map(|(i, l)| (i + 1, l.trim()))
        .filter(|(_, l)| !l.starts_with("//"))
}

fn violations(sources: &[(PathBuf, String)], needles: &[&str]) -> Vec<String> {
    let mut found = Vec::new();
    for (path, text) in sources {
        for (line_no, line) in code_lines(text) {
            for needle in needles {
                if line.to_lowercase().contains(&needle.to_lowercase()) {
                    found.push(format!(
                        "{}:{line_no}: `{needle}` in `{line}`",
                        path.display()
                    ));
                }
            }
        }
    }
    found
}

fn assert_absent(crates: &[&str], needles: &[&str]) {
    let sources: Vec<_> = crates.iter().flat_map(|c| crate_sources(c)).collect();
    let found = violations(&sources, needles);
    assert!(found.is_empty(), "policy violations:\n{}", found.join("\n"));
}

#[test]
fn framework_has_no_unsafe_leaks_or_threads_per_request() {
    assert_absent(
        &["unvs_web", "unvs_macros", "unvs_commons"],
        &[
            "unsafe {",
            "unsafe fn",
            "unsafe impl",
            "Box::leak",
            "thread::spawn",
            "std::thread",
            "spawn_blocking",
            "mem::forget",
            "transmute",
        ],
    );
    for name in ["unvs_web", "unvs", "unvs_macros", "unvs_commons", "example-app"] {
        let lib = fs::read_to_string(crate_root(name).join("src").join("lib.rs")).unwrap();
        assert!(
            lib.contains("#![forbid(unsafe_code)]"),
            "{name} must forbid unsafe code"
        );
    }
}

#[test]
fn sample_controllers_and_services_do_no_blocking_io() {
    let sources: Vec<_> = crate_sources("example-app")
        .into_iter()
        .filter(|(p, _)| {
            ["services.rs", "controllers.rs", "dto.rs", "lib.rs"]
                .iter()
                .any(|f| p.ends_with(f))
        })
        .collect();
    let found = violations(
        &sources,
        &[
            "unsafe {",
            "Box::leak",
            "std::fs",
            "std::net",
            "thread::sleep",
            "std::io::stdin",
            "reqwest::blocking",
            "block_on",
        ],
    );
    assert!(found.is_empty(), "policy violations:\n{}", found.join("\n"));
}

#[test]
fn commons_crate_is_independent_of_axum_and_http() {
    assert_absent(
        &["unvs_commons"],
        &[
            "axum",
            "http::",
            "hyper",
            "tower",
            "RequestContext",
            "thread_local",
            "unvs_web",
        ],
    );
    let manifest = fs::read_to_string(crate_root("unvs_commons").join("Cargo.toml")).unwrap();
    let dependencies = manifest
        .split("[dependencies]")
        .nth(1)
        .unwrap()
        .split("\n[")
        .next()
        .unwrap();
    for forbidden in ["axum", "http", "hyper", "tower"] {
        assert!(
            !dependencies
                .lines()
                .any(|l| l.trim_start().starts_with(forbidden)),
            "unvs_commons depends on {forbidden}"
        );
    }
}

#[test]
fn request_context_does_not_use_thread_locals() {
    assert_absent(&["unvs_web"], &["thread_local!", "LocalKey"]);
}
