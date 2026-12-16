use std::rc::Rc;

use crate::core::i18n::tr;
use crate::core::{config, tools};
use crate::panels::settings::content::{Context, Page, Style};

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

    let history_section = page.subsection(&main_section, &tr("Clipboard history"), "");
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
    page
}
