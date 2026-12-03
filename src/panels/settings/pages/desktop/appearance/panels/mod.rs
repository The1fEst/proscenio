pub mod cheatsheet;
pub mod dock;
pub mod sidebars;

use serde_json::Value;
use std::rc::Rc;

use crate::core::i18n::tr;
use crate::core::tools;
use crate::panels::settings::content::{Choice, Context, Page};

pub(super) fn choice(label: &str, icon: &'static str, value: &str) -> Choice {
    Choice {
        label: label.to_owned(),
        icon,
        value: Value::from(value),
    }
}

pub fn build(context: &Context) -> Rc<Page> {
    let page = Page::new(&context.theme, true);

    let panels_section = page.section("", "");
    for (icon, title, subtitle, id) in [
        (
            "call_to_action",
            "Dock",
            "Reveal, looks, pinned and ignored apps",
            "dock",
        ),
        (
            "side_navigation",
            "Sidebars",
            "Quick toggles, sliders and opening from the corners",
            "sidebars",
        ),
        (
            "keyboard_keys",
            "Cheat sheet",
            "Key symbols and keycap sizes",
            "cheatsheet",
        ),
    ] {
        page.link_row(
            &panels_section,
            icon,
            &tr(title),
            &tr(subtitle),
            context.subpage_opener(id),
        );
    }

    let osk_section = page.section("keyboard", &tr("On-screen keyboard"));
    page.tools_notice(
        &osk_section,
        &[&tools::YDOTOOL],
        &tr("the on-screen keyboard types nothing"),
    );
    page.config_switch(
        &osk_section,
        "keep",
        &tr("Pinned on startup"),
        "/osk/pinnedOnStartup",
        false,
    );
    page
}
