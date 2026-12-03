use gtk4::prelude::*;
use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::rc::Rc;

use crate::core::i18n::{tr, trn};
use crate::core::scope::Scope;
use crate::core::watch;
use crate::panels::settings::Settings;
use crate::panels::sidebar::quicktoggle::{CELL_HEIGHT, Glyph, Look, QuickToggle, Start};
use crate::services::updates::Updates;
use crate::services::updates::dotfiles::Status;
use crate::ui::theme::SharedTheme;
use crate::ui::widgets::layout::group::ButtonGroup;

const SPACING: f64 = 6.0;
const TILE_SPAN: i32 = 2;
const UPDATES_PAGE: &str = "updates";

thread_local! {
    static NAMES: RefCell<HashSet<&'static str>> = RefCell::default();
}

pub fn build(
    theme: &SharedTheme,
    updates: &Updates,
    settings: &Rc<Settings>,
    width: f64,
    close: Rc<dyn Fn()>,
    scope: &Scope,
) -> gtk4::Widget {
    let group = ButtonGroup::new(theme);
    group.set_spacing(SPACING);
    group.set_halign(gtk4::Align::Start);

    let tile_width = measure_tile_width(width, 2);
    let build_tile = || {
        let toggle = QuickToggle::new(
            theme,
            tile_width,
            TILE_SPAN,
            false,
            Glyph::Symbol,
            Start {
                slide_from: None,
                should_fade_in: false,
            },
        );
        let open_page = {
            let close = close.clone();
            let settings = settings.clone();
            Rc::new(move || {
                close();
                settings.open(Some(UPDATES_PAGE));
            })
        };
        toggle.connect_actions(open_page, None);
        toggle
    };
    let shell = build_tile();
    let system = build_tile();
    let dotfiles = build_tile();
    group.append(&shell.button);
    group.append(&system.button);
    let tile_count = Cell::new(2);

    let show = {
        let group = group.clone();
        let updates = updates.clone();
        move || {
            let is_busy = updates.job.get().is_some();
            group.set_visible(
                updates.is_shell_behind()
                    || updates.has_shell_check_failed()
                    || updates.is_dotfiles_behind()
                    || updates.is_upgrade_advised(),
            );
            let dotfiles_name = updates
                .dotfiles
                .borrow()
                .as_ref()
                .map(|registration| intern_name(&registration.name));
            let count = if dotfiles_name.is_some() { 3 } else { 2 };
            if tile_count.replace(count) != count {
                for tile in [&shell, &system, &dotfiles] {
                    tile.button
                        .set_base_size(measure_tile_width(width, count), CELL_HEIGHT);
                }
            }
            match (dotfiles_name.is_some(), dotfiles.button.parent().is_some()) {
                (true, false) => group.append(&dotfiles.button),
                (false, true) => dotfiles.button.unparent(),
                _ => {}
            }
            if let Some(name) = dotfiles_name {
                dotfiles.show(&build_dotfiles_look(
                    name,
                    updates.dotfiles_status.get(),
                    is_busy,
                ));
            }
            shell.show(&shell_look(updates.shell_status.get(), is_busy));
            system.show(&system_look(
                updates.count(),
                updates.has_package_manager.get(),
                updates.has_package_check_failed.get(),
                updates.is_upgrade_strongly_advised(),
                is_busy,
            ));
        }
    };
    show();
    scope.keep(updates.subscribe(show.clone()));
    scope.hold(watch::config("/updates", show));

    group.upcast()
}

fn measure_tile_width(row_width: f64, tile_count: u32) -> f64 {
    (row_width - SPACING * f64::from(tile_count - 1)) / f64::from(tile_count)
}

fn intern_name(name: &str) -> &'static str {
    NAMES.with_borrow_mut(|names| {
        if let Some(interned) = names.get(name) {
            return *interned;
        }
        let interned: &'static str = Box::leak(name.into());
        names.insert(interned);
        interned
    })
}

fn build_dotfiles_look(name: &'static str, status: Status, is_busy: bool) -> Look {
    let status_text = if is_busy {
        tr("Updating…")
    } else {
        status.summary()
    };
    Look {
        name,
        tooltip: String::new(),
        status: status_text,
        has_status: true,
        icon: "settings_applications".to_owned(),
        is_toggled: false,
        is_available: !is_busy && matches!(status, Status::Behind(_)),
    }
}

fn shell_look(status: Status, is_busy: bool) -> Look {
    let status_text = if is_busy {
        tr("Updating…")
    } else {
        status.summary()
    };
    Look {
        name: "Shell update",
        tooltip: String::new(),
        status: status_text,
        has_status: true,
        icon: "upgrade".to_owned(),
        is_toggled: false,
        is_available: !is_busy && matches!(status, Status::Behind(_)),
    }
}

fn system_look(
    count: i32,
    is_available: bool,
    has_check_failed: bool,
    is_advised: bool,
    is_busy: bool,
) -> Look {
    let status = if is_busy {
        tr("Updating…")
    } else if count > 0 {
        trn("%1 package", "%1 packages", count as u64)
    } else if has_check_failed {
        tr("Could not check for updates")
    } else {
        tr("Up to date")
    };
    Look {
        name: "System update",
        tooltip: String::new(),
        status,
        has_status: true,
        icon: "deployed_code_update".to_owned(),
        is_toggled: is_advised,
        is_available: !is_busy && is_available && count > 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::panels::settings::pages;

    #[test]
    fn a_tile_opens_a_settings_page_that_exists() {
        assert!(pages::subpage(UPDATES_PAGE).is_some());
    }

    #[test]
    fn a_tile_has_no_tooltip() {
        for look in [
            shell_look(Status::Behind(3), false),
            system_look(157, true, false, true, false),
            build_dotfiles_look("dots", Status::Behind(2), false),
        ] {
            assert!(look.tooltip.is_empty());
        }
    }

    #[test]
    fn a_dotfiles_tile_is_named_by_its_registration_and_shows_what_the_check_found() {
        let look =
            build_dotfiles_look(intern_name(&String::from("dots")), Status::Behind(2), false);
        assert_eq!(
            look,
            Look {
                name: "dots",
                tooltip: String::new(),
                status: trn("%1 commit behind", "%1 commits behind", 2),
                has_status: true,
                icon: "settings_applications".to_owned(),
                is_toggled: false,
                is_available: true,
            }
        );
        for status in [Status::UpToDate, Status::NoUpstream, Status::CheckFailed] {
            assert_eq!(
                build_dotfiles_look("dots", status, false),
                Look {
                    status: status.summary(),
                    is_available: false,
                    ..look.clone()
                }
            );
        }
        assert_eq!(
            build_dotfiles_look("dots", Status::Behind(2), true),
            Look {
                status: tr("Updating…"),
                is_available: false,
                ..look
            }
        );
    }

    #[test]
    fn a_shell_tile_shows_what_the_check_found() {
        let look = shell_look(Status::Behind(3), false);
        assert_eq!(
            look,
            Look {
                name: "Shell update",
                tooltip: String::new(),
                status: trn("%1 commit behind", "%1 commits behind", 3),
                has_status: true,
                icon: "upgrade".to_owned(),
                is_toggled: false,
                is_available: true,
            }
        );
        for status in [Status::UpToDate, Status::CheckFailed] {
            assert_eq!(
                shell_look(status, false),
                Look {
                    status: status.summary(),
                    is_available: false,
                    ..look.clone()
                }
            );
        }
        assert_eq!(
            shell_look(Status::CheckFailed, false).status,
            tr("Could not check for updates")
        );
        assert_eq!(
            shell_look(Status::Behind(3), true),
            Look {
                status: tr("Updating…"),
                is_available: false,
                ..look
            }
        );
    }

    #[test]
    fn a_name_is_interned_once() {
        let name = intern_name(&String::from("dots-interned"));
        assert!(std::ptr::eq(name, intern_name("dots-interned")));
    }

    #[test]
    fn three_tiles_share_the_row_that_two_fill() {
        assert_eq!(measure_tile_width(420.0, 2), 207.0);
        assert_eq!(measure_tile_width(420.0, 3), 136.0);
    }

    #[test]
    fn a_running_update_disables_both_tiles() {
        let mut shell = shell_look(Status::Behind(3), false);
        let mut system = system_look(157, true, false, true, false);
        assert!(shell.is_available && system.is_available);
        shell.status = tr("Updating…");
        shell.is_available = false;
        system.status = tr("Updating…");
        system.is_available = false;
        assert_eq!(shell_look(Status::Behind(3), true), shell);
        assert_eq!(system_look(157, true, false, true, true), system);
    }

    #[test]
    fn a_failed_package_check_is_not_shown_as_up_to_date() {
        assert_eq!(
            system_look(0, true, true, false, false).status,
            tr("Could not check for updates")
        );
        assert_eq!(
            system_look(0, true, false, false, false).status,
            tr("Up to date")
        );
    }
}
