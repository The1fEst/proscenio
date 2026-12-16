pub fn find_page(path: &str, ids: &[String], assigned: &[(&str, &str)]) -> Option<String> {
    if let Some((_, page)) = assigned.iter().find(|(file, _)| *file == path) {
        return Some((*page).to_owned());
    }
    let mut parts = path.rsplit('/');
    let stem = parts.next()?.strip_suffix(".rs")?;
    let name = if stem == "mod" { parts.next()? } else { stem };
    ids.iter().find(|id| *id == name).cloned()
}

pub fn check(
    sources: &[(String, Vec<String>)],
    ids: &[String],
    assigned: &[(&str, &str)],
    excluded: &[&str],
) -> Result<(), String> {
    let find_count = |path: &str| {
        sources
            .iter()
            .find(|(file, _)| file == path)
            .map(|(_, titles)| titles.len())
    };
    let mut problems = Vec::new();
    for (path, page) in assigned {
        if find_count(path).is_none() {
            problems.push(format!("assigned source {path} does not exist"));
        }
        if !ids.iter().any(|id| id == page) {
            problems.push(format!("assigned source {path} names unknown page {page}"));
        }
    }
    for path in excluded {
        match find_count(path) {
            None => problems.push(format!("excluded source {path} does not exist")),
            Some(0) => problems.push(format!("excluded source {path} has no settings any more")),
            Some(_) => {}
        }
    }
    for (path, titles) in sources {
        if !titles.is_empty()
            && find_page(path, ids, assigned).is_none()
            && !excluded.contains(&path.as_str())
        {
            problems.push(format!(
                "{path} holds settings that belong to no page ({}): assign it to its page \
                 in ASSIGNED_SOURCES or leave it out on purpose in EXCLUDED_SOURCES",
                titles.join(", ")
            ));
        }
    }
    if problems.is_empty() {
        Ok(())
    } else {
        Err(problems.join("\n"))
    }
}

pub fn check_titles(
    unresolved: &[(String, Vec<String>)],
    excluded: &[(&str, &str)],
) -> Result<(), String> {
    let mut problems = Vec::new();
    for (path, names) in unresolved {
        for name in names {
            if !excluded.contains(&(path.as_str(), name.as_str())) {
                problems.push(format!(
                    "{path} takes a row title from `{name}`, which the scan cannot resolve: put \
                     the titles in a literal table the scan reads, or list the pair in \
                     UNRESOLVED_TITLES"
                ));
            }
        }
    }
    for (path, name) in excluded {
        let is_unresolved = unresolved
            .iter()
            .any(|(file, names)| file == path && names.iter().any(|found| found == name));
        if !is_unresolved {
            problems.push(format!(
                "UNRESOLVED_TITLES lists `{name}` in {path}, which is no longer an unresolved title"
            ));
        }
    }
    if problems.is_empty() {
        Ok(())
    } else {
        Err(problems.join("\n"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids() -> Vec<String> {
        ["displays", "users"].map(str::to_owned).to_vec()
    }

    fn sources(entries: &[(&str, usize)]) -> Vec<(String, Vec<String>)> {
        entries
            .iter()
            .map(|(path, count)| {
                (
                    (*path).to_owned(),
                    (0..*count).map(|n| format!("Setting {n}")).collect(),
                )
            })
            .collect()
    }

    #[test]
    fn a_source_is_matched_by_stem_folder_or_assignment() {
        let assigned = [("desktop/displays/builder.rs", "displays")];
        let page = |path| find_page(path, &ids(), &assigned);
        assert_eq!(page("a/users.rs"), Some("users".to_owned()));
        assert_eq!(page("a/users/mod.rs"), Some("users".to_owned()));
        assert_eq!(
            page("desktop/displays/builder.rs"),
            Some("displays".to_owned())
        );
        assert_eq!(page("other/builder.rs"), None);
        assert_eq!(page("a/users/others.rs"), None);
    }

    #[test]
    fn unassigned_sources_with_settings_and_stale_entries_are_reported() {
        let files = sources(&[
            ("a/users.rs", 2),
            ("a/users/others.rs", 3),
            ("a/users/empty.rs", 0),
            ("a/primary.rs", 1),
        ]);
        let run = |assigned: &[(&str, &str)], excluded: &[&str]| {
            check(&files, &ids(), assigned, excluded)
        };
        assert_eq!(
            run(&[("a/users/others.rs", "users")], &["a/primary.rs"]),
            Ok(())
        );
        let error = run(&[], &["a/primary.rs"]).unwrap_err();
        assert!(
            error.contains("a/users/others.rs holds settings that belong to no page (Setting 0, Setting 1, Setting 2)"),
            "{error}"
        );
        let error = run(
            &[("a/users/others.rs", "users"), ("a/gone.rs", "users")],
            &["a/primary.rs", "a/users/empty.rs", "a/missing.rs"],
        )
        .unwrap_err();
        for expected in [
            "assigned source a/gone.rs does not exist",
            "excluded source a/users/empty.rs has no settings any more",
            "excluded source a/missing.rs does not exist",
        ] {
            assert!(error.contains(expected), "{error}");
        }
    }

    #[test]
    fn unresolved_titles_and_stale_exclusions_are_reported() {
        let found = vec![("a/row.rs".to_owned(), vec!["label".to_owned()])];
        assert_eq!(check_titles(&found, &[("a/row.rs", "label")]), Ok(()));
        let error = check_titles(&found, &[]).unwrap_err();
        assert!(
            error.contains("a/row.rs takes a row title from `label`"),
            "{error}"
        );
        let error =
            check_titles(&found, &[("a/row.rs", "label"), ("a/row.rs", "name")]).unwrap_err();
        assert!(error.contains("lists `name` in a/row.rs"), "{error}");
    }
}
