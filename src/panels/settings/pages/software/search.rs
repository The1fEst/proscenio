use gtk4::glib;
use gtk4::prelude::*;
use std::rc::Rc;

use crate::core::i18n::tr;
use crate::core::{config, tools};
use crate::panels::settings::content::{Context, Page, Style};
use crate::services::files::clipboard::ClipboardHistory;
use crate::ui::widgets::display::text;
use crate::ui::widgets::overlay::windowdialog::{self, Place, WindowDialog};

const DIALOG_WIDTH: f64 = 420.0;

fn build_deletion_dialog(page: &Page, history: &Rc<ClipboardHistory>) -> Rc<WindowDialog> {
    let dialog = WindowDialog::new(&page.theme, None);
    dialog.set_background_width(DIALOG_WIDTH);
    dialog.column.add(
        &windowdialog::title(&tr("Delete the clipboard history?")),
        Place::wide(),
    );
    let description = text::styled(&tr("Every stored copy is removed for good"));
    text::set_color(&description, "colOnSurfaceVariant");
    description.set_xalign(0.0);
    description.set_wrap(true);
    dialog.column.add(&description, Place::wide());
    let (buttons, place) = windowdialog::button_row();
    buttons.append(&windowdialog::spacer());
    let cancel_button = windowdialog::button(&page.theme, &tr("Cancel"));
    cancel_button.connect_clicked({
        let dialog = Rc::downgrade(&dialog);
        move |_| {
            if let Some(dialog) = dialog.upgrade() {
                dialog.dismiss();
            }
        }
    });
    buttons.append(&cancel_button);
    let delete_button = windowdialog::button(&page.theme, &tr("Delete"));
    delete_button.connect_clicked({
        let dialog = Rc::downgrade(&dialog);
        let history = history.clone();
        move |_| {
            let Some(dialog) = dialog.upgrade() else {
                return;
            };
            dialog.dismiss();
            let history = history.clone();
            glib::spawn_future_local(async move { history.clear().await });
        }
    });
    buttons.append(&delete_button);
    dialog.column.add(&buttons, place);
    dialog
}

fn add_history_section(page: &Rc<Page>, parent: &gtk4::Box, context: &Context) {
    let history_section = page.subsection(parent, &tr("Clipboard history"), "");
    let line = page.row(&history_section);
    let history_switch = page.config_switch(
        &line,
        "content_paste",
        &tr("Remember what you copy"),
        "/search/clipboardHistory/enable",
        true,
    );
    page.tip(
        &history_switch.button,
        &tr(
            "When off, what you copy is neither read nor stored.\nStored entries stay in the launcher and can still be copied, pasted and deleted.",
        ),
    );
    let history = context.services.clipboard_history.clone();
    let has_history = history.is_some();
    let delete_button = page.square_icon_button(&line, "delete", &tr("Delete stored history"), {
        let page = Rc::downgrade(page);
        let present_dialog = context.dialog_presenter();
        move || {
            if let (Some(page), Some(history)) = (page.upgrade(), &history) {
                present_dialog(build_deletion_dialog(&page, history));
            }
        }
    });
    delete_button.set_sensitive(has_history);

    let (entry_row, _) = page.config_spin(
        &history_section,
        "history",
        &tr("Entries to keep"),
        "/search/clipboardHistory/entryLimit",
        config::CLIPBOARD_ENTRY_LIMIT,
        config::CLIPBOARD_ENTRY_LIMIT_RANGE,
        50,
    );
    let (size_row, _) = page.config_spin(
        &history_section,
        "database",
        &tr("Size limit (MB)"),
        "/search/clipboardHistory/sizeLimitMegabytes",
        config::CLIPBOARD_SIZE_LIMIT_MEGABYTES,
        config::CLIPBOARD_SIZE_LIMIT_RANGE_MEGABYTES,
        16,
    );
    for row in [&entry_row, &size_row] {
        page.tip(
            row,
            &tr("Lowering it deletes the oldest entries that no longer fit"),
        );
    }
}

pub fn build(context: &Context) -> Rc<Page> {
    let page = Page::new(&context.theme, true);
    let main_section = page.section("", "");

    let sloppy_switch = page.config_switch(
        &main_section,
        "",
        &tr("Use Levenshtein distance-based algorithm instead of fuzzy"),
        "/search/sloppy",
        false,
    );
    page.tip(
        &sloppy_switch.button,
        &tr(
            "Could be better if you make a ton of typos,\nbut results can be weird and might not work with acronyms\n(e.g. \"GIMP\" might not give you the paint program)",
        ),
    );

    let (delay_row, _) = page.config_spin(
        &main_section,
        "av_timer",
        &tr("Non-app result delay (ms)"),
        "/search/nonAppResultDelay",
        30,
        (0, 500),
        10,
    );
    page.tip(
        &delay_row,
        &tr("Delays the expensive result types (math, commands, web) so typing stays smooth"),
    );

    let prefixes_section = page.subsection(&main_section, &tr("Prefixes"), "");
    page.tools_notice(
        &prefixes_section,
        &[&tools::QALC],
        &tr("math results never show"),
    );
    page.config_switch(
        &prefixes_section,
        "bolt",
        &tr("Show default actions without a prefix"),
        "/search/prefix/showDefaultActionsWithoutPrefix",
        true,
    );
    let first_row = page.uniform_row(&prefixes_section);
    for (placeholder, pointer, default) in [
        ("Apps", "/search/prefix/app", ">"),
        ("Action", "/search/prefix/action", "/"),
        ("Clipboard", "/search/prefix/clipboard", ";"),
        ("Emojis", "/search/prefix/emojis", ":"),
    ] {
        page.config_text(
            &first_row,
            Style::Filled,
            &tr(placeholder),
            pointer,
            default,
        );
    }
    let second_row = page.uniform_row(&prefixes_section);
    for (placeholder, pointer, default) in [
        ("Math", "/search/prefix/math", "="),
        ("Shell command", "/search/prefix/shellCommand", "$"),
    ] {
        page.config_text(
            &second_row,
            Style::Filled,
            &tr(placeholder),
            pointer,
            default,
        );
    }

    add_history_section(&page, &main_section, context);
    page
}
