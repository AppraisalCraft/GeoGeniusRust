//! What is published with the crates, and what the documents promise about themselves.

use std::fs::read_to_string;
use std::path::{Path, PathBuf};
use std::process::Command;

const PACKAGES: [&str; 3] = ["geogenius", "geogenius-us-providers", "geogenius-cli"];

fn repository() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn text(path: &str) -> String {
    let path = repository().join(path);
    let text = read_to_string(&path).unwrap_or_else(|error| panic!("{}: {error}", path.display()));
    // A checkout on Windows may have other line ends.
    text.replace("\r\n", "\n")
}

/// Every file below these paths, without what builds leave there.
fn files(paths: &[&str]) -> Vec<PathBuf> {
    let mut left: Vec<PathBuf> = paths.iter().map(|path| repository().join(path)).collect();
    let mut files = Vec::new();
    while let Some(path) = left.pop() {
        if path.is_file() {
            files.push(path);
        } else if path.file_name().is_some_and(|name| name != "target") {
            let entries = path.read_dir().unwrap();
            left.extend(entries.map(|entry| entry.unwrap().path()));
        }
    }
    files
}

/// The fenced block that starts with this line.
fn block<'a>(text: &'a str, from: &str) -> &'a str {
    let start = text.find(from).unwrap_or_else(|| panic!("no {from:?}"));
    let rest = &text[start..];
    &rest[..rest.find("\n```").unwrap()]
}

#[test]
fn every_package_ships_its_license_and_no_fixtures() {
    for package in PACKAGES {
        let listed = Command::new(env!("CARGO"))
            .args([
                "package",
                "--list",
                "--allow-dirty",
                "--offline",
                "-p",
                package,
            ])
            .current_dir(repository())
            .output()
            .unwrap();
        let errors = String::from_utf8_lossy(&listed.stderr);
        assert!(listed.status.success(), "{package}: {errors}");
        let listed = String::from_utf8(listed.stdout).unwrap().replace('\\', "/");
        let listed: Vec<&str> = listed.lines().collect();
        for wanted in ["LICENSE", "README.md", "Cargo.toml"] {
            assert!(listed.contains(&wanted), "{package} lacks {wanted}");
        }
        // Cargo adds the commit by itself.
        for file in listed
            .iter()
            .filter(|file| **file != ".cargo_vcs_info.json")
        {
            let unwanted = ["tests/", "compat/", "conformance/", "docs/"]
                .iter()
                .any(|dir| file.starts_with(dir))
                || [".csv", ".zip", ".ggr", ".json", ".geojson"]
                    .iter()
                    .any(|end| file.ends_with(end));
            assert!(!unwanted, "{package} ships {file}");
        }
    }
}

#[test]
fn license_copies_are_identical() {
    let license = text("LICENSE");
    assert!(license.starts_with("MIT License"));
    for package in PACKAGES {
        assert_eq!(text(&format!("crates/{package}/LICENSE")), license);
    }
}

#[test]
fn readme_example_is_the_lib_doc_example() {
    let first = "use geogenius::catalog::Catalog;\n";
    let docs: String = text("crates/geogenius/src/lib.rs")
        .lines()
        .map_while(|line| line.strip_prefix("//!"))
        .map(|line| line.strip_prefix(' ').unwrap_or(line))
        // Hidden from readers.
        .filter(|line| !line.starts_with("# "))
        .map(|line| format!("{line}\n"))
        .collect();
    assert_eq!(block(&text("README.md"), first), block(&docs, first));
}

#[test]
fn differences_doc_lists_every_accepted_default() {
    let spec = text("docs/superpowers/specs/2026-12-26-geogenius-rust-design.md");
    let section = spec.split("\n## 15. ").nth(1).unwrap();
    let section = section.split("\n## ").next().unwrap();
    let numbers = |text: &str, prefix: &str| -> Vec<u32> {
        text.lines()
            .filter_map(|line| line.strip_prefix(prefix)?.split_once(". ")?.0.parse().ok())
            .collect()
    };
    let defaults = numbers(section, "");
    assert_eq!(defaults, (1..=21).collect::<Vec<_>>());
    let differences = text("docs/guide/differences-from-elixir.md");
    assert_eq!(numbers(&differences, "### "), defaults);
}

#[test]
fn links_between_documents_lead_somewhere() {
    let mut documents = files(&["docs/guide"]);
    documents.push(repository().join("README.md"));
    documents.retain(|path| path.extension().is_some_and(|end| end == "md"));
    assert!(documents.len() >= 7);
    for document in documents {
        let text = read_to_string(&document).unwrap();
        for link in text.split("](").skip(1) {
            let link = link.split(')').next().unwrap();
            if link.starts_with("http") {
                continue;
            }
            let (file, anchor) = link.split_once('#').unwrap_or((link, ""));
            let target = match file {
                "" => document.clone(),
                file => document.parent().unwrap().join(file),
            };
            assert!(target.exists(), "{}: {link}", document.display());
            let found = anchor.is_empty()
                || read_to_string(&target)
                    .unwrap()
                    .lines()
                    .filter(|line| line.starts_with('#'))
                    .any(|heading| slug(heading) == anchor);
            assert!(found, "{}: {link}", document.display());
        }
    }
}

/// The anchor GitHub gives a heading.
fn slug(heading: &str) -> String {
    heading
        .trim_start_matches('#')
        .trim()
        .to_lowercase()
        .chars()
        .filter(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '_'))
        .map(|c| if c == ' ' { '-' } else { c })
        .collect()
}

#[test]
fn docs_and_sources_contain_no_local_paths() {
    // Put together here, so that this file does not contain them.
    let homes = [["/Us", "ers/"], ["/ho", "me/"], [":\\Us", "ers\\"]].map(|parts| parts.concat());
    for file in files(&["README.md", "docs", "conformance", "crates", "compat"]) {
        let Ok(text) = read_to_string(&file) else {
            continue;
        };
        for home in &homes {
            for (at, _) in text.match_indices(home.as_str()) {
                let name = text[at + home.len()..].chars().next();
                let named = name.is_some_and(|c| c.is_alphanumeric());
                assert!(!named, "{} names a directory in {home}", file.display());
            }
        }
    }
}
