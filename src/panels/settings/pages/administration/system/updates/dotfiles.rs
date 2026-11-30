use gtk4::prelude::*;
use std::rc::Rc;

use super::header_actions;
use crate::core::i18n::tr;
use crate::panels::settings::content::{Context, Page};
use crate::services::updates::Job;
use crate::services::updates::dotfiles::Status;
use crate::ui::widgets::layout::centered::Centered;

pub fn add_section(page: &Rc<Page>, context: &Context) {
    let updates = context.services.updates.clone();
    let (section, check_indicator) = page.busy_section("settings_applications", " ");
    let title_label = find_title_label(&section);
    let (check_button, update_button) = header_actions(page, &section, &updates, Job::Dotfiles);
    let (commits_button, summary_label) = page.link_row_with_button(
        &section,
        "commit",
        &tr("Commits"),
        " ",
        context.subpage_opener("dotfilescommits"),
    );

    let show_state = {
        let updates = updates.clone();
        move || {
            let registration = updates.dotfiles.borrow();
            if let Some(container) = section.parent() {
                container.set_visible(registration.is_some());
            }
            let Some(registration) = registration.as_ref() else {
                return;
            };
            if let Some(title_label) = &title_label {
                title_label.set_text(&registration.name);
            }
            let status = updates.dotfiles_status.get();
            let is_behind = matches!(status, Status::Behind(_));
            summary_label.set_text(&status.summary());
            commits_button.set_sensitive(is_behind);
            let is_checking = updates.is_refreshing_dotfiles.get();
            check_indicator.area.set_visible(is_checking);
            check_indicator.set_loading(is_checking);
            check_button.set_visible(!is_behind);
            check_button.set_sensitive(!is_checking && updates.job.get() != Some(Job::Dotfiles));
            update_button.set_visible(is_behind);
            update_button.set_sensitive(updates.can_start(Job::Dotfiles));
        }
    };
    show_state();
    page.keep(updates.subscribe(show_state));
}

fn find_title_label(section: &gtk4::Box) -> Option<gtk4::Label> {
    let header = section.prev_sibling()?;
    std::iter::successors(header.first_child(), |child| child.next_sibling())
        .filter(|child| child.is::<Centered>())
        .find_map(|child| child.first_child().and_downcast::<gtk4::Label>())
}
