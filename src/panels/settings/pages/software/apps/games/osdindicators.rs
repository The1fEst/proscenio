use std::rc::Rc;

use crate::core::config;
use crate::core::i18n::tr;
use crate::panels::settings::content::{Context, Page};

pub fn build(context: &Context) -> Rc<Page> {
    let page = Page::new(&context.theme, true);
    let section = page.section("", "");
    for (icon, label, pointer) in [
        ("volume_up", tr("Volume"), config::GAMES_HIDE_OSD_VOLUME),
        (
            "light_mode",
            tr("Brightness"),
            config::GAMES_HIDE_OSD_BRIGHTNESS,
        ),
        (
            "backlight_high",
            tr("Keyboard brightness"),
            config::GAMES_HIDE_OSD_KEYBOARD_BACKLIGHT,
        ),
        (
            "shift_lock",
            tr("Caps Lock"),
            config::GAMES_HIDE_OSD_CAPS_LOCK,
        ),
        ("dialpad", tr("Num Lock"), config::GAMES_HIDE_OSD_NUM_LOCK),
        (
            "keyboard",
            tr("Keyboard layout"),
            config::GAMES_HIDE_OSD_KEYBOARD_LAYOUT,
        ),
        ("mic", tr("Microphone"), config::GAMES_HIDE_OSD_MICROPHONE),
        (
            "speaker",
            tr("Audio output"),
            config::GAMES_HIDE_OSD_AUDIO_OUTPUT,
        ),
        (
            "speed",
            tr("Power Profile"),
            config::GAMES_HIDE_OSD_POWER_PROFILE,
        ),
    ] {
        let switch = page.switch(&section, icon, &label, move |is_on| {
            config::store_value(pointer, serde_json::Value::Bool(is_on));
        });
        switch.bind(move || config::is_osd_hidden_over_games(pointer));
        page.refresh_on("/games", &switch);
    }
    page
}
