use gtk4::prelude::*;
use serde_json::Value;
use std::rc::Rc;

use crate::core::config;
use crate::core::i18n::tr;
use crate::panels::settings::content::{Context, Page};
use crate::panels::settings::pages::desktop::appearance::panels::choice;
use crate::ui::widgets::display::text;
use crate::ui::widgets::input::selection::Selection;

const SUPER_KEY: &str = "/cheatsheet/superKey";
const SUPER_KEYS: [&str; 19] = [
    config::CHEATSHEET_SUPER_KEY,
    "\u{e8e5}",
    "\u{f0a21}",
    "\u{ebc6}",
    "\u{f033d}",
    "\u{f08c7}",
    "\u{f322}",
    "\u{f312}",
    "\u{e7e6}",
    "\u{e77d}",
    "\u{ef72}",
    "\u{f111b}",
    "\u{e7d9}",
    "\u{f1b6}",
    "\u{e711}",
    "\u{2318}",
    "\u{f0032}",
    "\u{f07cd}",
    "\u{f268}",
];

pub fn build(context: &Context) -> Rc<Page> {
    let page = Page::new(&context.theme, true);

    let cheatsheet_section = page.section("", "");
    let super_key_section = page.subsection(
        &cheatsheet_section,
        &tr("Super key symbol"),
        &tr("You can also manually edit cheatsheet.superKey"),
    );
    let key_selection = Selection::with_family(
        &page.theme,
        SUPER_KEYS.iter().map(|key| choice(key, "", key)).collect(),
        text::Family::Nerd,
        |value| config::store_value(SUPER_KEY, value),
    );
    let show_key = {
        let key_selection = Rc::downgrade(&key_selection);
        move || {
            if let Some(key_selection) = key_selection.upgrade() {
                key_selection.set_current(
                    &config::value(SUPER_KEY).unwrap_or(Value::from(config::CHEATSHEET_SUPER_KEY)),
                );
            }
        }
    };
    show_key();
    page.watch(SUPER_KEY, show_key);
    super_key_section.append(&key_selection.root);
    page.keep(key_selection);

    let symbols_section = page.subsection(&cheatsheet_section, &tr("Symbols"), "");
    for (icon, label, pointer, tip, default) in [
        (
            "\u{f0635}",
            "Use macOS-like symbols for mods keys",
            "/cheatsheet/useMacSymbol",
            "e.g. \u{f0634}  for Ctrl, \u{f0635}  for Alt, \u{f0636}  for Shift, etc",
            false,
        ),
        (
            "\u{f12b6}",
            "Use symbols for function keys",
            "/cheatsheet/useFnSymbol",
            "e.g. \u{f12ab} for F1, \u{f12b6}  for F12",
            true,
        ),
        (
            "\u{f037d}",
            "Use symbols for mouse",
            "/cheatsheet/useMouseSymbol",
            "Replace \u{f1550}   for \"Scroll ↓\", \u{f1551}   \"Scroll ↑\", L\u{f037d}   \"LMB\", R\u{f037d}   \"RMB\", \u{f1552}   \"Scroll ↑/↓\" and ⇞/⇟ for \"Page_↑/↓\"",
            true,
        ),
    ] {
        let switch = page.config_switch(&symbols_section, icon, &tr(label), pointer, default);
        page.tip(&switch.button, &tr(tip));
    }
    let keycaps_section = page.subsection(&cheatsheet_section, &tr("Keycaps"), "");
    let split_switch = page.config_switch(
        &keycaps_section,
        "highlight_keyboard_focus",
        &tr("Split buttons"),
        "/cheatsheet/splitButtons",
        false,
    );
    page.tip(
        &split_switch.button,
        &tr(
            "Display modifiers and keys in multiple keycap (e.g., \"Ctrl + A\" instead of \"Ctrl A\" or \"\u{f0634} + A\" instead of \"\u{f0634} A\")",
        ),
    );
    let sizes_row = page.uniform_row(&keycaps_section);
    page.config_spin(
        &sizes_row,
        "",
        &tr("Keybind font size"),
        "/cheatsheet/fontSize/key",
        12,
        (8, 30),
        1,
    );
    page.config_spin(
        &sizes_row,
        "",
        &tr("Description font size"),
        "/cheatsheet/fontSize/comment",
        12,
        (8, 30),
        1,
    );
    page
}
