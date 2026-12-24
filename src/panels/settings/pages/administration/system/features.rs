use gtk4::glib;
use gtk4::prelude::*;
use proscenio_protocol::catalog::{self, Feature};
use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::rc::Rc;

use super::about;
use super::updates::{add_progress, append_to_header};
use crate::core::i18n::tr;
use crate::panels::settings::content::{Context, Page};
use crate::services::updates::features::{self, Availability, KEYRING_PACKAGE, PackageState};
use crate::services::updates::{Job, Updates};
use crate::ui::theme::{pixel_size, rounding};
use crate::ui::widgets::display::text;
use crate::ui::widgets::input::ripple::{Look, RippleButton};
use crate::ui::widgets::layout::centered::Centered;

const ROW_HEIGHT: i32 = 56;
const ROW_PADDING: i32 = 12;
const ROW_SPACING: i32 = 12;
const BUTTON_SPACING: i32 = 4;
const KEYRING_GUIDE: &str = "docs/switching-to-oo7";

struct FeatureRow {
    feature: &'static Feature,
    button: RippleButton,
    check_box: gtk4::Label,
    detail_label: gtk4::Label,
    guide_button: Option<RippleButton>,
}

pub fn build(context: &Context) -> Rc<Page> {
    let page = Page::new(&context.theme, true);
    add_section(
        &page,
        &context.services.updates,
        context.subpage_opener("updates"),
    );
    page
}

pub fn add_section(page: &Rc<Page>, updates: &Updates, updates_opener: impl Fn() + 'static) {
    let section = page.section("extension", &tr("Optional features"));
    let package_state: Rc<RefCell<Option<PackageState>>> = Rc::default();
    let has_aur_helper = Rc::new(Cell::new(false));
    let selected_summaries: Rc<RefCell<HashSet<&'static str>>> = Rc::default();
    let (install_button, _) = page.icon_button("download", true, &tr("Install"), {
        let (updates, package_state, selected_summaries) = (
            updates.clone(),
            package_state.clone(),
            selected_summaries.clone(),
        );
        move || {
            let Some(state) = package_state.borrow().clone() else {
                return;
            };
            let has_aur_helper = features::has_aur_helper();
            let selected_summaries = selected_summaries.borrow();
            let selected_features: Vec<&Feature> = catalog::features()
                .filter(|feature| {
                    selected_summaries.contains(feature.summary)
                        && state
                            .find_availability(feature, has_aur_helper)
                            .is_installable()
                })
                .collect();
            let (repository_packages, aur_packages) = state.split_packages(&selected_features);
            updates.install(repository_packages, aur_packages);
        }
    });
    append_to_header(&section, &[&install_button]);
    let has_check_failed = Rc::new(Cell::new(false));
    let failure_label = text::styled(&tr("Could not check the packages"));
    text::set_color(&failure_label, "colSubtext");
    failure_label.set_xalign(0.0);
    section.append(&failure_label);

    let rows: Vec<FeatureRow> = catalog::GROUPS
        .iter()
        .flat_map(|group| {
            let subsection = page.subsection(&section, &tr(group.title), "");
            group
                .features
                .iter()
                .map(move |feature| build_feature_row(page, &subsection, feature))
        })
        .collect();

    let row_buttons: Vec<(RippleButton, &'static str)> = rows
        .iter()
        .map(|row| (row.button.clone(), row.feature.summary))
        .collect();

    let output_box = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    let outcome_label = text::styled("");
    outcome_label.set_xalign(0.0);
    outcome_label.set_wrap(true);
    output_box.append(&outcome_label);
    add_progress(page, &output_box, updates);
    section.append(&output_box);
    let outdated_notice = page.notice(
        &section,
        "update",
        &tr("The system may be out of date. Update it first, then install again."),
    );
    let (updates_button, _) = page.link_row_with_button(
        &section,
        "system_update_alt",
        &tr("Updates"),
        &tr("Install package and shell updates"),
        updates_opener,
    );

    let show_state: Rc<dyn Fn()> = Rc::new({
        let (updates, package_state, has_aur_helper, has_check_failed, selected_summaries) = (
            updates.clone(),
            package_state.clone(),
            has_aur_helper.clone(),
            has_check_failed.clone(),
            selected_summaries.clone(),
        );
        move || {
            failure_label.set_visible(has_check_failed.get());
            let is_installing = updates.job.get() == Some(Job::Install);
            let state = package_state.borrow();
            let selected_summaries = selected_summaries.borrow();
            let mut has_selection = false;
            for row in &rows {
                let availability = state
                    .as_ref()
                    .map(|state| state.find_availability(row.feature, has_aur_helper.get()));
                let is_selectable = availability.is_some_and(Availability::is_installable);
                let is_checked = is_selectable && selected_summaries.contains(row.feature.summary);
                has_selection |= is_checked;
                row.button.set_sensitive(is_selectable && !is_installing);
                if let Some(guide_button) = &row.guide_button {
                    guide_button.set_visible(availability == Some(Availability::OtherKeyring));
                }
                let is_box_checked = is_checked || availability == Some(Availability::Present);
                row.check_box.set_text(if is_box_checked {
                    "check_box"
                } else {
                    "check_box_outline_blank"
                });
                text::set_symbol_font(
                    &row.check_box,
                    pixel_size::LARGER as f64,
                    if is_box_checked { 1.0 } else { 0.0 },
                );
                let packages = row.feature.packages.join(", ");
                row.detail_label.set_text(&match availability {
                    Some(Availability::Present) => format!("{packages} · {}", tr("Installed")),
                    Some(Availability::Incomplete) => {
                        format!("{packages} · {}", tr("Not set up"))
                    }
                    Some(Availability::Aur) => format!("{packages} · {}", tr("AUR")),
                    Some(Availability::AurWithoutHelper) => {
                        format!("{packages} · {}", tr("Needs paru or yay"))
                    }
                    Some(Availability::OtherKeyring) => tr("Another keyring is installed"),
                    Some(Availability::Repositories) | None => packages,
                });
            }
            install_button.set_sensitive(has_selection && updates.can_start(Job::Install));
            let is_install_shown = updates.last_job.get() == Some(Job::Install)
                && (is_installing || updates.last_job_succeeded.get().is_some());
            output_box.set_visible(is_install_shown);
            let is_update_needed = updates.last_job.get() == Some(Job::Install)
                && updates.job.get().is_none()
                && updates.is_system_outdated.get();
            outdated_notice.set_visible(is_update_needed);
            updates_button.set_visible(is_update_needed);
            outcome_label.set_text(&match updates.last_job_succeeded.get() {
                _ if is_installing => tr("Installing…"),
                Some(true) => tr("Done"),
                Some(false) => match updates.low_space.borrow().as_ref() {
                    Some(low_space) => low_space.describe(),
                    None => tr("Failed"),
                },
                None => String::new(),
            });
        }
    });

    let load = {
        let load_count = Rc::new(Cell::new(0u32));
        let show_state = Rc::downgrade(&show_state);
        move || {
            let count = load_count.get().wrapping_add(1);
            load_count.set(count);
            let (load_count, package_state, has_aur_helper, has_check_failed, show_state) = (
                load_count.clone(),
                package_state.clone(),
                has_aur_helper.clone(),
                has_check_failed.clone(),
                show_state.clone(),
            );
            glib::spawn_future_local(async move {
                let state = features::load_package_state().await;
                if load_count.get() != count {
                    return;
                }
                has_aur_helper.set(features::has_aur_helper());
                has_check_failed.set(state.is_none());
                package_state.replace(state);
                if let Some(show_state) = show_state.upgrade() {
                    show_state();
                }
            });
        }
    };
    for (button, summary) in row_buttons {
        button.connect_clicked({
            let selected_summaries = selected_summaries.clone();
            let show_state = Rc::downgrade(&show_state);
            move |_| {
                {
                    let mut selected_summaries = selected_summaries.borrow_mut();
                    if !selected_summaries.remove(summary) {
                        selected_summaries.insert(summary);
                    }
                }
                if let Some(show_state) = show_state.upgrade() {
                    show_state();
                }
            }
        });
    }
    load();
    show_state();
    let was_running = Cell::new(updates.job.get().is_some());
    page.keep(updates.subscribe({
        let (updates, show_state) = (updates.clone(), show_state.clone());
        move || {
            let is_running = updates.job.get().is_some();
            if was_running.replace(is_running) && !is_running {
                load();
            }
            show_state();
        }
    }));
    page.keep(show_state);
}

fn build_feature_row(page: &Page, parent: &gtk4::Box, feature: &'static Feature) -> FeatureRow {
    let button = RippleButton::new(&page.theme);
    button.set_radius(rounding::SMALL as f64);
    button.set_look(Look {
        background: |theme| theme.colors.col_layer2,
        ..Look::default()
    });
    button.set_size_request(-1, ROW_HEIGHT);
    let row = gtk4::Box::new(gtk4::Orientation::Horizontal, ROW_SPACING);
    let check_box = text::symbol("check_box_outline_blank", pixel_size::LARGER as f64);
    text::set_color(&check_box, "colOnSecondaryContainer");
    row.append(&Centered::integral(&check_box));
    let lines = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    lines.set_hexpand(true);
    lines.set_valign(gtk4::Align::Center);
    let title_label = text::styled(&tr(feature.summary));
    text::set_color(&title_label, "colOnLayer2");
    title_label.set_xalign(0.0);
    title_label.set_wrap(true);
    lines.append(&Centered::filling_width(&title_label));
    let detail_label = text::styled_sized("", pixel_size::SMALLER);
    text::set_color(&detail_label, "colSubtext");
    detail_label.set_xalign(0.0);
    detail_label.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    lines.append(&Centered::filling_width(&detail_label));
    row.append(&lines);
    button.set_content(&row, ROW_PADDING, 0);
    button.set_hexpand(true);
    let buttons = gtk4::Box::new(gtk4::Orientation::Horizontal, BUTTON_SPACING);
    buttons.append(&button);
    parent.append(&buttons);
    let guide_button = feature.packages.contains(&KEYRING_PACKAGE).then(|| {
        let guide_button =
            page.square_icon_button(&buttons, "auto_stories", &tr("Documentation"), || {
                about::open(&format!("{}{KEYRING_GUIDE}", about::DOCUMENTATION));
            });
        guide_button.set_valign(gtk4::Align::Center);
        guide_button.set_visible(false);
        guide_button
    });
    FeatureRow {
        feature,
        button,
        check_box,
        detail_label,
        guide_button,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn the_keyring_guide_is_a_documentation_page() {
        let page = format!("docs/content/{KEYRING_GUIDE}.md");
        assert!(
            Path::new(env!("CARGO_MANIFEST_DIR")).join(&page).is_file(),
            "{page}"
        );
    }
}
