use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::core::paths;

type Root = fn() -> PathBuf;

const KEPT_PACKAGES: usize = 2;
const PACKAGE_FOLDERS: [&str; 2] = ["package", "dotfiles/packages"];
const RETIRED: [(Root, &str); 2] = [(paths::state, "todo.json"), (paths::cache, "coverart")];

pub fn start() {
    std::thread::spawn(|| {
        let cache = paths::cache();
        for folder in PACKAGE_FOLDERS {
            prune_packages(&cache.join(folder));
        }
        let retired: Vec<(PathBuf, &str)> =
            RETIRED.iter().map(|(root, name)| (root(), *name)).collect();
        remove_retired(&retired);
    });
}

pub fn remove_entry(path: &Path) -> io::Result<()> {
    let result = match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_dir() => fs::remove_dir_all(path),
        Ok(_) => fs::remove_file(path),
        Err(error) => Err(error),
    };
    match result {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

fn report(path: &Path, error: &io::Error) {
    eprintln!("cleanup: {}: {error}", path.display());
}

fn remove_retired(retired: &[(PathBuf, &str)]) {
    for (root, name) in retired {
        let path = root.join(name);
        if let Err(error) = remove_entry(&path) {
            report(&path, &error);
        }
    }
}

fn parse_package_name(file_name: &str) -> Option<&str> {
    let (stem, extension) = file_name.rsplit_once(".pkg.tar")?;
    if !extension.is_empty() && !extension.starts_with('.')
        || extension.trim_start_matches('.').contains('.')
    {
        return None;
    }
    let mut fields = stem.rsplitn(4, '-');
    let name = fields.nth(3)?;
    (!name.is_empty()).then_some(name)
}

fn prune_packages(folder: &Path) {
    match fs::symlink_metadata(folder) {
        Ok(metadata) if metadata.is_dir() => {}
        Ok(_) => return,
        Err(error) => {
            if error.kind() != io::ErrorKind::NotFound {
                report(folder, &error);
            }
            return;
        }
    }
    let entries = match fs::read_dir(folder) {
        Ok(entries) => entries,
        Err(error) => return report(folder, &error),
    };
    let mut by_name: HashMap<String, Vec<(SystemTime, PathBuf)>> = HashMap::new();
    for entry in entries.flatten() {
        let file_name = entry.file_name();
        let Some(name) = file_name.to_str().and_then(parse_package_name) else {
            continue;
        };
        let Ok(modified) = entry.metadata().and_then(|metadata| metadata.modified()) else {
            continue;
        };
        if entry.file_type().is_ok_and(|kind| kind.is_file()) {
            by_name
                .entry(name.to_owned())
                .or_default()
                .push((modified, entry.path()));
        }
    }
    for mut packages in by_name.into_values() {
        packages.sort_by(|a, b| b.cmp(a));
        for (_, path) in packages.into_iter().skip(KEPT_PACKAGES) {
            let mut signature = path.clone().into_os_string();
            signature.push(".sig");
            for path in [path, PathBuf::from(signature)] {
                if let Err(error) = remove_entry(&path) {
                    report(&path, &error);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;
    use std::time::Duration;

    fn fresh_folder(name: &str) -> PathBuf {
        let folder =
            std::env::temp_dir().join(format!("proscenio-cleanup-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(&folder).unwrap();
        folder
    }

    fn write_aged(path: &Path, hours: u64) {
        fs::write(path, b"data").unwrap();
        fs::File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(SystemTime::now() - Duration::from_secs(hours * 3600))
            .unwrap();
    }

    fn list_names(folder: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(folder)
            .unwrap()
            .flatten()
            .map(|entry| entry.file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn only_a_well_formed_package_file_name_gives_a_name() {
        let cases = [
            (
                "fEst-proscenio-1:r288.a86fc98-1-x86_64.pkg.tar.zst",
                Some("fEst-proscenio"),
            ),
            (
                "fEst-proscenio-r226.5449648-1-x86_64.pkg.tar.zst",
                Some("fEst-proscenio"),
            ),
            ("tool-1-1-any.pkg.tar", Some("tool")),
            ("weird.pkg.tar.zst", None),
            ("tool-1-1-any.pkg.tarx", None),
            ("a-b-c.pkg.tar.zst", None),
            ("-1-1-any.pkg.tar.zst", None),
            ("x-1-1-any.pkg.tar.zst.sig", None),
            ("notes.txt", None),
        ];
        for (file_name, expected) in cases {
            assert_eq!(parse_package_name(file_name), expected, "{file_name}");
        }
    }

    #[test]
    fn the_two_newest_built_packages_of_each_name_stay_with_their_signatures() {
        let folder = fresh_folder("packages");
        let outside = fresh_folder("packages-outside");
        let files = [
            ("fEst-proscenio-1:r288.a86fc98-1-x86_64.pkg.tar.zst", 5),
            ("fEst-proscenio-r226.5449648-1-x86_64.pkg.tar.zst", 1),
            ("fEst-proscenio-1:r9.aaaaaaa-1-x86_64.pkg.tar.zst", 3),
            ("fEst-proscenio-1:r100.bbbbbbb-1-x86_64.pkg.tar.zst", 2),
            ("dots-extra-1.0-1-any.pkg.tar.xz", 9),
            ("dots-extra-1.2-1-any.pkg.tar.xz", 8),
            ("dots-extra-1.1-1-any.pkg.tar.xz", 7),
        ];
        for (file, age) in files {
            write_aged(&folder.join(file), age);
            write_aged(&folder.join(format!("{file}.sig")), age);
        }
        for file in [
            "weird.pkg.tar.zst",
            "notes.txt",
            "PKGBUILD",
            "orphan-1-1-any.pkg.tar.zst.sig",
        ] {
            write_aged(&folder.join(file), 20);
        }
        write_aged(&outside.join("target"), 30);
        symlink(
            outside.join("target"),
            folder.join("link-1-1-any.pkg.tar.zst"),
        )
        .unwrap();
        fs::create_dir(folder.join("folder-1-1-any.pkg.tar.zst")).unwrap();

        prune_packages(&folder);

        let mut kept = vec![
            "fEst-proscenio-r226.5449648-1-x86_64.pkg.tar.zst",
            "fEst-proscenio-r226.5449648-1-x86_64.pkg.tar.zst.sig",
            "fEst-proscenio-1:r100.bbbbbbb-1-x86_64.pkg.tar.zst",
            "fEst-proscenio-1:r100.bbbbbbb-1-x86_64.pkg.tar.zst.sig",
            "dots-extra-1.2-1-any.pkg.tar.xz",
            "dots-extra-1.2-1-any.pkg.tar.xz.sig",
            "dots-extra-1.1-1-any.pkg.tar.xz",
            "dots-extra-1.1-1-any.pkg.tar.xz.sig",
            "weird.pkg.tar.zst",
            "notes.txt",
            "PKGBUILD",
            "orphan-1-1-any.pkg.tar.zst.sig",
            "link-1-1-any.pkg.tar.zst",
            "folder-1-1-any.pkg.tar.zst",
        ];
        kept.sort();
        assert_eq!(list_names(&folder), kept);
        assert!(outside.join("target").exists());
        let _ = fs::remove_dir_all(&folder);
        let _ = fs::remove_dir_all(&outside);
    }

    #[test]
    fn a_package_folder_that_is_a_link_or_missing_is_left_alone() {
        let root = fresh_folder("plain-root");
        let outside = fresh_folder("plain-outside");
        prune_packages(&root.join("package"));
        for index in 1..=3 {
            write_aged(&outside.join(format!("x-{index}-1-any.pkg.tar.zst")), index);
        }
        symlink(&outside, root.join("package")).unwrap();

        prune_packages(&root.join("package"));

        assert_eq!(list_names(&outside).len(), 3);
        let _ = fs::remove_dir_all(&root);
        let _ = fs::remove_dir_all(&outside);
    }

    #[test]
    fn retired_files_and_folders_go_without_touching_link_targets() {
        let root = fresh_folder("retired");
        let outside = fresh_folder("retired-outside");
        fs::write(outside.join("target"), b"keep").unwrap();
        fs::write(root.join("todo.json"), b"[]").unwrap();
        fs::create_dir_all(root.join("coverart")).unwrap();
        fs::write(root.join("coverart/image"), b"png").unwrap();
        symlink(outside.join("target"), root.join("coverart/link")).unwrap();
        symlink(&outside, root.join("folder-link")).unwrap();
        fs::write(root.join("kept.json"), b"{}").unwrap();

        remove_retired(&[
            (root.clone(), "todo.json"),
            (root.clone(), "coverart"),
            (root.clone(), "folder-link"),
            (root.clone(), "missing"),
            (root.join("missing-root"), "todo.json"),
        ]);

        assert_eq!(list_names(&root), ["kept.json"]);
        assert_eq!(fs::read(outside.join("target")).unwrap(), b"keep");
        let _ = fs::remove_dir_all(&root);
        let _ = fs::remove_dir_all(&outside);
    }

    #[test]
    fn a_tool_folder_goes_with_its_links_but_not_their_targets() {
        let root = fresh_folder("tools");
        let outside = fresh_folder("tools-outside");
        let tools = root.join("hyprpm-tools");
        fs::create_dir_all(&tools).unwrap();
        fs::write(outside.join("tool"), b"binary").unwrap();
        symlink(outside.join("tool"), tools.join("tool")).unwrap();

        remove_entry(&tools).unwrap();
        remove_entry(&tools).unwrap();

        assert!(!tools.exists());
        assert_eq!(fs::read(outside.join("tool")).unwrap(), b"binary");
        let _ = fs::remove_dir_all(&root);
        let _ = fs::remove_dir_all(&outside);
    }
}
