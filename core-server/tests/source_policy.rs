//! AC14: framework source contains no unsafe code, `Box::leak`, or thread-per-request
//! machinery, and sample async handlers do no direct blocking I/O.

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

fn crate_sources(name: &str) -> Vec<(PathBuf, String)> {
    // framework-core is the workspace root package; the other crates live under `crates/`.
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR"));
    let root = match name {
        "framework-core" => workspace.join("src"),
        other => workspace.join("crates").join(other).join("src"),
    };
    let mut files = Vec::new();
    rust_files(&root, &mut files);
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

fn assert_absent(crates: &[&str], needles: &[&str]) {
    let mut violations = Vec::new();
    for name in crates {
        for (path, text) in crate_sources(name) {
            for (line_no, line) in code_lines(&text) {
                for needle in needles {
                    if line.contains(needle) {
                        violations.push(format!(
                            "{}:{line_no}: `{needle}` in `{line}`",
                            path.display()
                        ));
                    }
                }
            }
        }
    }
    assert!(
        violations.is_empty(),
        "policy violations:\n{}",
        violations.join("\n")
    );
}

#[test]
fn framework_has_no_unsafe_leaks_or_threads_per_request() {
    assert_absent(
        &["framework-core", "framework-macros"],
        &[
            "unsafe {",
            "unsafe fn",
            "unsafe impl",
            "Box::leak",
            "thread::spawn",
            "std::thread",
            "spawn_blocking",
        ],
    );
    for name in ["framework-core", "framework-macros", "example-app"] {
        let lib = crate_sources(name)
            .into_iter()
            .find(|(p, _)| p.ends_with("lib.rs"))
            .unwrap()
            .1;
        assert!(
            lib.contains("#![forbid(unsafe_code)]"),
            "{name} must forbid unsafe code"
        );
    }
}

#[test]
fn sample_handlers_do_no_blocking_io() {
    assert_absent(
        &["example-app"],
        &[
            "unsafe {",
            "Box::leak",
            "std::fs",
            "std::net",
            "thread::sleep",
            "std::io::stdin",
            "reqwest::blocking",
        ],
    );
}
