#[path = "src/panels/settings/scan.rs"]
mod scan;
#[path = "src/panels/settings/sources.rs"]
mod sources;

use std::fmt::Write;
use std::process::Command;

const PAGES: &str = "src/panels/settings/pages";
const ASSIGNED_SOURCES: [(&str, &str); 4] = [
    ("desktop/displays/builder.rs", "displays"),
    ("administration/system/updates/hyprlandplugin.rs", "updates"),
    ("administration/system/users/others.rs", "users"),
    ("software/notifications/applications.rs", "notificationapps"),
];
const UNRESOLVED_TITLES: [(&str, &str); 2] = [
    ("desktop/power.rs", "title"),
    ("input/keyboard/mod.rs", "title"),
];
const EXCLUDED_SOURCES: [&str; 7] = [
    "mod.rs",
    "administration/system/updates/commits.rs",
    "administration/system/updates/dotfiles.rs",
    "desktop/displays/primary.rs",
    "connectivity/network/connection/interfaces.rs",
    "connectivity/network/connection/vpn.rs",
    "connectivity/network/connection/wireguard.rs",
];

fn main() {
    println!("cargo:rerun-if-changed=protocols/ext-data-control-v1.xml");
    println!("cargo:rerun-if-changed=protocols/hyprland-ctm-control-v1.xml");
    println!("cargo:rerun-if-changed=protocols/hyprland-focus-grab-v1.xml");
    println!("cargo:rerun-if-changed=protocols/hyprland-global-shortcuts-v1.xml");
    println!("cargo:rerun-if-changed=protocols/hyprland-lock-notify-v1.xml");
    println!("cargo:rerun-if-changed=protocols/hyprland-toplevel-export-v1.xml");
    println!("cargo:rerun-if-changed=protocols/linux-dmabuf-v1.xml");
    settings_index();
    version();
}

fn git(arguments: &[&str]) -> Option<String> {
    let output = Command::new("git").args(arguments).output().ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

fn version() {
    if let Some(log) = git(&["rev-parse", "--git-path", "logs/HEAD"]) {
        println!("cargo:rerun-if-changed={log}");
    }
    let version = match (
        git(&["rev-list", "--count", "HEAD"]),
        git(&["rev-parse", "--short", "HEAD"]),
    ) {
        (Some(count), Some(hash)) => format!("r{count}.{hash}"),
        _ => std::env::var("CARGO_PKG_VERSION").unwrap_or_default(),
    };
    println!("cargo:rustc-env=PROSCENIO_VERSION={version}");
}

fn settings_index() {
    println!("cargo:rerun-if-changed={PAGES}");
    println!("cargo:rerun-if-changed=src/panels/settings/scan.rs");
    let ids = read_page_ids();
    let mut sources = Vec::new();
    collect_sources(std::path::Path::new(PAGES), &mut sources);
    sources.sort();
    let titles: Vec<(String, Vec<String>)> = sources
        .iter()
        .map(|(path, text)| {
            let found = scan::settings(text).into_iter();
            (path.clone(), found.map(|setting| setting.title).collect())
        })
        .collect();
    if let Err(problems) = sources::check(&titles, &ids, &ASSIGNED_SOURCES, &EXCLUDED_SOURCES) {
        panic!("settings index sources:\n{problems}");
    }
    let unresolved: Vec<(String, Vec<String>)> = sources
        .iter()
        .map(|(path, text)| (path.clone(), scan::find_unresolved_titles(text)))
        .collect();
    if let Err(problems) = sources::check_titles(&unresolved, &UNRESOLVED_TITLES) {
        panic!("settings index titles:\n{problems}");
    }
    let mut index = String::from("&[\n");
    for (path, text) in &sources {
        let Some(page) = sources::find_page(path, &ids, &ASSIGNED_SOURCES) else {
            continue;
        };
        for setting in scan::settings(text) {
            let _ = writeln!(
                index,
                "    Setting {{ page: {page:?}, path: &{:?}, title: {:?} }},",
                setting.path, setting.title
            );
        }
    }
    index.push_str("]\n");
    let out = std::path::PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR"));
    std::fs::write(out.join("settings_index.rs"), index).expect("the settings index");
}

fn read_page_ids() -> Vec<String> {
    let source = std::fs::read_to_string(format!("{PAGES}/mod.rs"))
        .expect("the settings pages module source");
    source
        .lines()
        .filter_map(|line| line.trim().strip_prefix("id: \"")?.strip_suffix("\","))
        .map(str::to_owned)
        .collect()
}

fn collect_sources(directory: &std::path::Path, sources: &mut Vec<(String, String)>) {
    let entries = std::fs::read_dir(directory).expect("a settings pages directory");
    for path in entries.filter_map(|entry| entry.ok().map(|entry| entry.path())) {
        if path.is_dir() {
            collect_sources(&path, sources);
            continue;
        }
        if path.extension().is_none_or(|extension| extension != "rs") {
            continue;
        }
        println!("cargo:rerun-if-changed={}", path.display());
        let text = std::fs::read_to_string(&path).expect("a settings page source");
        let relative = path
            .strip_prefix(PAGES)
            .expect("a path inside the pages folder");
        sources.push((relative.to_string_lossy().into_owned(), text));
    }
}
