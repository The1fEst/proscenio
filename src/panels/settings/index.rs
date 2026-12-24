use std::collections::{HashMap, HashSet};
use std::iter::once;

use crate::core::i18n::{self, tr};
use crate::core::shell;
use crate::panels::settings::pages::{self, PAGES, SUBPAGES};
use crate::services::updates::flatpak;

const TRAIL_SEPARATOR: &str = " › ";

pub struct Setting {
    pub page: &'static str,
    pub path: &'static [&'static str],
    pub title: &'static str,
}

const SETTINGS: &[Setting] = include!(concat!(env!("OUT_DIR"), "/settings_index.rs"));

#[derive(Clone, Debug, PartialEq)]
pub struct Hit {
    pub page: &'static str,
    pub path: &'static [&'static str],
    pub title: String,
    pub trail: String,
    pub is_setting: bool,
}

struct Entry {
    hit: Hit,
    titles: Vec<String>,
    rest: String,
}

pub struct Index {
    translations: HashMap<&'static str, Vec<String>>,
    is_flatpak_installed: bool,
}

fn is_listed(title: &str, is_flatpak_installed: bool) -> bool {
    is_flatpak_installed || !title.contains("Flatpak")
}

fn page_name(id: &str) -> &'static str {
    pages::subpage(id)
        .map(|subpage| subpage.title)
        .or_else(|| pages::index_of(id).map(|index| PAGES[index].name))
        .unwrap_or("")
}

fn localize(text: &str) -> String {
    tr(text).replace("%1", shell::name())
}

fn keys() -> HashSet<&'static str> {
    PAGES
        .iter()
        .map(|page| page.name)
        .chain(SUBPAGES.iter().map(|subpage| subpage.title))
        .chain(
            SETTINGS
                .iter()
                .flat_map(|setting| once(setting.title).chain(setting.path.iter().copied())),
        )
        .collect()
}

impl Index {
    pub fn new() -> Self {
        Index {
            translations: i18n::every_translation(&keys()),
            is_flatpak_installed: flatpak::is_installed(),
        }
    }

    fn variants(&self, text: &'static str) -> impl Iterator<Item = String> + '_ {
        once(text)
            .chain(
                self.translations
                    .get(text)
                    .into_iter()
                    .flatten()
                    .map(String::as_str),
            )
            .map(|variant| variant.replace("%1", shell::name()).to_lowercase())
    }

    fn entry(
        &self,
        hit: Hit,
        title: &'static str,
        trail: &[&'static str],
        keywords: &str,
    ) -> Entry {
        let titles = self
            .variants(title)
            .chain(once(hit.title.to_lowercase()))
            .collect();
        let rest = trail
            .iter()
            .flat_map(|part| self.variants(part))
            .chain(once(keywords.to_lowercase()))
            .collect::<Vec<_>>()
            .join(" ");
        Entry { hit, titles, rest }
    }

    fn entries(&self) -> impl Iterator<Item = Entry> + '_ {
        let rail = PAGES.iter().map(|page| {
            let hit = Hit {
                page: page.id,
                path: &[],
                title: localize(page.name),
                trail: String::new(),
                is_setting: false,
            };
            self.entry(hit, page.name, &[], &page.keywords.join(" "))
        });
        let subpages = SUBPAGES.iter().enumerate().filter_map(|(index, subpage)| {
            let is_listed_earlier = SUBPAGES[..index]
                .iter()
                .any(|earlier| earlier.title == subpage.title && earlier.parent == subpage.parent);
            if is_listed_earlier {
                return None;
            }
            let parent = page_name(subpage.parent);
            let hit = Hit {
                page: subpage.id,
                path: &[],
                title: localize(subpage.title),
                trail: localize(parent),
                is_setting: false,
            };
            Some(self.entry(hit, subpage.title, &[parent], ""))
        });
        let settings = SETTINGS
            .iter()
            .filter(|setting| !page_name(setting.page).is_empty())
            .filter(|setting| is_listed(setting.title, self.is_flatpak_installed))
            .filter(|setting| {
                !SUBPAGES.iter().any(|subpage| {
                    subpage.title == setting.title
                        && (subpage.parent == setting.page || subpage.id == setting.page)
                })
            })
            .map(|setting| {
                let trail: Vec<&'static str> = once(page_name(setting.page))
                    .chain(setting.path.iter().copied())
                    .collect();
                let hit = Hit {
                    page: setting.page,
                    path: setting.path,
                    title: localize(setting.title),
                    trail: trail
                        .iter()
                        .map(|part| localize(part))
                        .collect::<Vec<_>>()
                        .join(TRAIL_SEPARATOR),
                    is_setting: true,
                };
                self.entry(hit, setting.title, &trail, "")
            });
        rail.chain(subpages).chain(settings)
    }

    pub fn search(&self, query: &str) -> Vec<Hit> {
        let query = query.trim().to_lowercase();
        let terms: Vec<&str> = query.split_whitespace().collect();
        if terms.is_empty() {
            return Vec::new();
        }
        let holds_every_term = |text: &str| terms.iter().all(|term| text.contains(term));
        let mut ranked_hits: Vec<((u8, bool, bool), Hit)> = self
            .entries()
            .filter_map(|entry| {
                let tier = if entry.titles.iter().any(|title| title.starts_with(&query)) {
                    0
                } else if entry.titles.iter().any(|title| holds_every_term(title)) {
                    1
                } else if holds_every_term(&format!("{} {}", entry.titles.join(" "), entry.rest)) {
                    2
                } else {
                    return None;
                };
                let is_exact = entry.titles.contains(&query);
                Some(((tier, entry.hit.is_setting, !is_exact), entry.hit))
            })
            .collect();
        ranked_hits.sort_by_key(|(rank, _)| *rank);
        ranked_hits.into_iter().map(|(_, hit)| hit).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn search(language: &str, query: &str) -> Vec<Hit> {
        i18n::use_language(language);
        Index::new().search(query)
    }

    fn titles(query: &str) -> Vec<String> {
        search("en_US", query)
            .into_iter()
            .map(|hit| hit.title)
            .collect()
    }

    #[test]
    fn the_lock_screen_blur_switch_is_found_under_its_subpage() {
        let hit = search("en_US", "enable blur")
            .into_iter()
            .find(|hit| hit.page == "lock")
            .expect("the lock blur switch");
        assert_eq!(
            hit,
            Hit {
                page: "lock",
                path: &["Style: Blurred"],
                title: "Enable blur".to_owned(),
                trail: "Screen Lock › Style: Blurred".to_owned(),
                is_setting: true,
            }
        );
    }

    #[test]
    fn settings_built_outside_the_page_files_are_found_under_their_page() {
        for (query, page) in [
            ("linear light blending", "displays"),
            ("hyprland plugin", "updates"),
            ("other users", "users"),
        ] {
            let hits = search("en_US", query);
            assert!(
                hits.iter().any(|hit| hit.page == page && hit.is_setting),
                "{query}: {hits:?}"
            );
        }
        for (query, page, path) in [
            ("screen snip", "utilitybuttons", &[][..]),
            (
                "moving past the last workspace wraps around",
                "multitasking",
                &["Workspaces"][..],
            ),
            (
                "font roundness",
                "background",
                &["Widget: Clock", "Digital clock settings"][..],
            ),
            ("volume", "sidebars", &["Sliders"][..]),
        ] {
            let hits = search("en_US", query);
            assert!(
                hits.iter()
                    .any(|hit| hit.page == page && hit.path == path && hit.is_setting),
                "{query}: {hits:?}"
            );
        }
        for (query, page, title) in [
            ("every file type", "apps", "Every file type"),
            ("every window rule", "apps", "Every window rule"),
            ("recognize games", "apps", "Recognize games"),
            ("every app", "notifications", "Every app"),
        ] {
            let hits = search("en_US", query);
            assert!(
                hits.iter()
                    .any(|hit| hit.page == page && hit.is_setting && hit.title == title),
                "{query}: {hits:?}"
            );
        }
        let hit = search("en_US", "linear light blending")
            .into_iter()
            .find(|hit| hit.page == "displays")
            .expect("the linear blending switch");
        assert_eq!(hit.path, &["All displays"]);
    }

    #[test]
    fn mouse_settings_are_found_under_their_sections() {
        for (query, page, path) in [
            ("paste with a middle click", "mouse", &["General"][..]),
            ("scroll button", "mouse", &["Mouse", "Scrolling"][..]),
            ("changing workspace", "mouse", &["Pointer"][..]),
            ("drag lock", "touchpad", &["Clicking"][..]),
        ] {
            let hits = search("en_US", query);
            assert!(
                hits.iter()
                    .any(|hit| hit.page == page && hit.path == path && hit.is_setting),
                "{query}: {hits:?}"
            );
        }
    }

    #[test]
    fn the_screen_wake_switches_are_found_under_power_saving() {
        for query in ["mouse movement", "on a key press"] {
            let hits = search("en_US", query);
            assert!(
                hits.iter().any(|hit| hit.page == "power"
                    && hit.path == ["Power Saving"]
                    && hit.is_setting),
                "{query}: {hits:?}"
            );
        }
    }

    #[test]
    fn window_effects_are_found_under_their_subsections() {
        for (query, path) in [
            ("pop-up menus", "Blur"),
            ("glow inside", "Shadows"),
            ("glow opacity", "Shadows"),
            ("behind their dialogs", "Dimming"),
            ("motion blur", "Moving & resizing"),
            ("wobbly", "Moving & resizing"),
        ] {
            let hits = search("en_US", query);
            assert!(
                hits.iter()
                    .any(|hit| hit.page == "windows" && hit.path == [path] && hit.is_setting),
                "{query}: {hits:?}"
            );
        }
    }

    #[test]
    fn the_gap_settings_are_found_under_their_subsections() {
        for (query, subsection) in [
            ("floating windows", "Spacing"),
            ("between snapped windows", "Snapping"),
        ] {
            let hits = search("en_US", query);
            assert!(
                hits.iter().any(|hit| hit.page == "multitasking"
                    && hit.path == ["Tiling", subsection]
                    && hit.is_setting),
                "{query}: {hits:?}"
            );
        }
    }

    #[test]
    fn a_link_row_titled_like_its_subpage_is_found_once() {
        let hits = search("en_US", "keyboard options");
        let found: Vec<(&str, bool)> = hits
            .iter()
            .filter(|hit| hit.title == "Keyboard options")
            .map(|hit| (hit.page, hit.is_setting))
            .collect();
        assert_eq!(found, [("keyoptions", false)]);
    }

    #[test]
    fn a_section_titled_like_its_own_subpage_is_found_once() {
        for (title, page) in [
            ("App rules", "inputrules"),
            ("Event log", "inputlog"),
            ("Treat as a game", "gamesincluded"),
            ("Do not treat as a game", "gamesexcluded"),
            ("Apps the close shortcut leaves open", "closekept"),
            ("VPN", "vpnconnections"),
            ("Virtual interfaces", "virtualconnections"),
        ] {
            let found: Vec<(&str, bool)> = search("en_US", title)
                .iter()
                .filter(|hit| hit.title == title)
                .map(|hit| (hit.page, hit.is_setting))
                .collect();
            assert_eq!(found, [(page, false)], "{title}");
        }
    }

    #[test]
    fn subpages_titled_rules_are_told_apart_by_their_parents() {
        let found: Vec<(&str, String)> = search("en_US", "Rules")
            .iter()
            .filter(|hit| hit.title == "Rules" && !hit.is_setting)
            .map(|hit| (hit.page, hit.trail.clone()))
            .collect();
        assert_eq!(
            found,
            [
                ("windowrulelist", "Window rules".to_owned()),
                ("firewallrules", "Firewall".to_owned()),
            ]
        );
    }

    #[test]
    fn titles_that_start_with_the_query_come_first_then_titles_holding_it_then_trails() {
        let hits = search("en_US", "blur");
        let ranks: Vec<u8> = hits
            .iter()
            .map(|hit| {
                let title = hit.title.to_lowercase();
                if title.starts_with("blur") {
                    0
                } else if title.contains("blur") {
                    1
                } else {
                    2
                }
            })
            .collect();
        assert!(ranks.windows(2).all(|pair| pair[0] <= pair[1]), "{ranks:?}");
        assert!(ranks.contains(&2));
        assert_eq!(hits[0].title, "Blur");
    }

    #[test]
    fn subpages_with_the_same_title_and_parent_are_found_once() {
        let hits: Vec<Hit> = search("en_US", "commits")
            .into_iter()
            .filter(|hit| !hit.is_setting)
            .collect();
        assert_eq!(
            hits.iter().map(|hit| hit.page).collect::<Vec<_>>(),
            ["shellcommits"]
        );
    }

    #[test]
    fn pages_are_found_by_name_and_keyword() {
        let net = titles("net");
        assert_eq!(net[0], "Network");
        assert!(net.contains(&"Wi-Fi".to_owned()));
        assert!(titles("volume").contains(&"Sound".to_owned()));
        for query in ["encrypted", "keyring"] {
            assert!(titles(query).contains(&"Privacy & Security".to_owned()));
        }
        assert!(titles("  ").is_empty());
        assert!(titles("nothing like this").is_empty());
    }

    #[test]
    fn the_flatpak_settings_are_listed_only_when_flatpak_is_installed() {
        assert!(is_listed("Include Flatpak apps", true));
        assert!(!is_listed("Include Flatpak apps", false));
        assert!(!is_listed("Flatpak", false));
        assert!(is_listed("Enable update checks", false));
        assert!(Index::new().is_flatpak_installed || titles("flatpak").is_empty());
    }

    #[test]
    fn a_shell_name_placeholder_reads_as_the_shell() {
        assert!(
            titles("hyprlock").contains(&format!("Use Hyprlock (instead of {})", shell::name()))
        );
    }

    #[test]
    fn a_query_in_another_language_finds_the_setting_shown_in_the_interface_language() {
        assert_eq!(titles("мышь")[0], "Mouse & Touchpad");
        let hit = search("ru_RU", "enable blur")
            .into_iter()
            .find(|hit| hit.page == "lock")
            .expect("the lock blur switch");
        assert_eq!(hit.title, "Включить размытие");
        assert_eq!(hit.trail, "Блокировка экрана › Размытие");
        assert_eq!(search("ru_RU", "mouse")[0].title, "Мышь и тачпад");
    }
}
