use std::rc::Rc;

use crate::core::i18n::tr;
use crate::core::tools;
use crate::panels::settings::content::{Context, Page};

const POWER_PROFILES: &str = "net.hadess.PowerProfiles";
const NO_POWER_PROFILES: &str = "power-profiles-daemon is not on the system bus, so the Performance Profile button does nothing. It comes with the power-profiles-daemon package.";

pub fn build(context: &Context) -> Rc<Page> {
    let page = Page::new(&context.theme, true);

    let buttons_section = page.section("", "");
    page.tools_notice(
        &buttons_section,
        &[
            &tools::GRIM,
            &tools::MAGICK,
            &tools::WL_COPY,
            &tools::HYPRPICKER,
            &tools::MAYIDO,
            &tools::WPCTL,
            &tools::WF_RECORDER,
            &tools::SLURP,
        ],
        &tr("the buttons that run them do nothing"),
    );
    if !tools::has_system_service(POWER_PROFILES) {
        page.notice(&buttons_section, "info", &tr(NO_POWER_PROFILES));
    }
    let rows: [&[(&str, &str, &str, bool)]; 4] = [
        &[
            (
                "content_cut",
                "Screen snip",
                "/bar/utilButtons/showScreenSnip",
                false,
            ),
            (
                "colorize",
                "Color picker",
                "/bar/utilButtons/showColorPicker",
                false,
            ),
        ],
        &[
            (
                "keyboard",
                "Keyboard toggle",
                "/bar/utilButtons/showKeyboardToggle",
                false,
            ),
            ("mic", "Mic toggle", "/bar/utilButtons/showMicToggle", false),
        ],
        &[
            (
                "dark_mode",
                "Dark/Light toggle",
                "/bar/utilButtons/showDarkModeToggle",
                false,
            ),
            (
                "speed",
                "Performance Profile toggle",
                "/bar/utilButtons/showPerformanceProfileToggle",
                false,
            ),
        ],
        &[
            (
                "videocam",
                "Record",
                "/bar/utilButtons/showScreenRecord",
                false,
            ),
            (
                "edit_note",
                "Notepad",
                "/bar/utilButtons/showNotepad",
                false,
            ),
        ],
    ];
    for items in rows {
        let row = page.uniform_row(&buttons_section);
        for &(icon, label, pointer, default) in items {
            page.config_switch(&row, icon, &tr(label), pointer, default);
        }
    }
    page
}
