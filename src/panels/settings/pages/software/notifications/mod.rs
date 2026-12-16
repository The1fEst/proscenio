pub mod applications;

use serde_json::Value;
use std::cell::RefCell;
use std::rc::Rc;

use crate::core::config;
use crate::core::i18n::tr;
use crate::panels::settings::content::{Context, Page};
use crate::platform::hyprland::hypr;
use crate::services::overlay::notifications;

pub fn build(context: &Context) -> Rc<Page> {
    let page = Page::new(&context.theme, true);

    let main_section = page.section("", "");
    let notification_service = context.services.notifications.clone();
    let silent_switch = page.switch(
        &main_section,
        "notifications_paused",
        &tr("Do not disturb"),
        {
            let notification_service = notification_service.clone();
            move |is_on| notification_service.set_silent(is_on)
        },
    );
    silent_switch.bind(move || notification_service.is_silent.get());
    page.refresh_on("/notifications/silent", &silent_switch);
    page.tip(
        &silent_switch.button,
        &tr("Notifications still arrive and are kept; they just do not pop up."),
    );

    let sharing_switch = page.config_switch(
        &main_section,
        "screen_share",
        &tr("Hide popups while sharing the screen"),
        notifications::HIDE_WHILE_SHARING,
        true,
    );
    page.tip(
        &sharing_switch.button,
        &tr("While an app shares the screen, notifications go to the sidebar without popping up"),
    );

    let (timeout_row, _) = page.config_spin(
        &main_section,
        "av_timer",
        &tr("Stays on screen for (ms)"),
        "/notifications/timeout",
        config::NOTIFICATION_TIMEOUT_MILLIS,
        config::NOTIFICATION_TIMEOUT_RANGE_MILLIS,
        1000,
    );
    page.tip(
        &timeout_row,
        &tr("Used for notifications that do not ask for a time of their own"),
    );

    let placement_section = page.subsection(&main_section, &tr("Placement"), "");
    let force_monitor_switch = page.config_switch(
        &placement_section,
        "monitor",
        &tr("Always on one display"),
        "/notifications/forceMonitor/enable",
        false,
    );
    page.tip(
        &force_monitor_switch.button,
        &tr("With multiple monitors, keeps notifications on the one picked below"),
    );

    let monitor_entries = Rc::new(RefCell::new(Vec::new()));
    let monitor_combo = page.combo(&placement_section, "monitor");
    let update_monitor_combo = Rc::new({
        let monitor_combo = Rc::downgrade(&monitor_combo);
        let monitor_entries = monitor_entries.clone();
        move || {
            let Some(monitor_combo) = monitor_combo.upgrade() else {
                return;
            };
            let monitors = monitors();
            let selected_name = config::value_str("/notifications/forceMonitor/name");
            let index = monitors
                .iter()
                .position(|(_, name)| Some(name) == selected_name.as_ref())
                .unwrap_or(0);
            let labels: Vec<String> = monitors.iter().map(|(label, _)| label.clone()).collect();
            monitor_combo.set_items(&labels, index as i32);
            monitor_combo.set_enabled(config::value_bool(
                "/notifications/forceMonitor/enable",
                false,
            ));
            monitor_entries.replace(monitors);
        }
    });
    update_monitor_combo();
    monitor_combo.connect_activated(move |index| {
        if let Some((_, name)) = monitor_entries.borrow().get(index) {
            config::store_value(
                "/notifications/forceMonitor/name",
                Value::from(name.as_str()),
            );
        }
    });
    page.watch("/notifications/forceMonitor", {
        let update_monitor_combo = update_monitor_combo.clone();
        move || update_monitor_combo()
    });
    page.keep(context.services.events.subscribe(move |event, _| {
        if matches!(
            event,
            "monitoradded" | "monitoraddedv2" | "monitorremoved" | "monitorremovedv2"
        ) {
            update_monitor_combo();
        }
    }));

    let applications_section = page.section("apps", &tr("Applications"));
    page.link_row(
        &applications_section,
        "",
        &tr("Every app"),
        &tr("Pop up, keep, sound and urgency for each app that has sent a notification"),
        context.subpage_opener("notificationapps"),
    );

    let osd_section = page.section("voting_chip", &tr("On-screen display"));
    page.config_spin(
        &osd_section,
        "av_timer",
        &tr("Stays on screen for (ms)"),
        "/osd/timeout",
        config::OSD_TIMEOUT_MILLIS,
        (100, 3000),
        100,
    );
    let lock_keys_row = page.uniform_row(&osd_section);
    page.config_switch(
        &lock_keys_row,
        "shift_lock",
        &tr("Caps Lock"),
        config::OSD_CAPS_LOCK,
        true,
    );
    page.config_switch(
        &lock_keys_row,
        "dialpad",
        &tr("Num Lock"),
        config::OSD_NUM_LOCK,
        true,
    );
    let input_row = page.uniform_row(&osd_section);
    page.config_switch(
        &input_row,
        "keyboard",
        &tr("Keyboard layout"),
        config::OSD_KEYBOARD_LAYOUT,
        true,
    );
    page.config_switch(
        &input_row,
        "mic",
        &tr("Microphone"),
        config::OSD_MICROPHONE,
        true,
    );
    let output_row = page.uniform_row(&osd_section);
    page.config_switch(
        &output_row,
        "speaker",
        &tr("Audio output"),
        config::OSD_AUDIO_OUTPUT,
        true,
    );
    page.config_switch(
        &output_row,
        "speed",
        &tr("Power Profile"),
        config::OSD_POWER_PROFILE,
        true,
    );
    page
}

pub fn monitors() -> Vec<(String, String)> {
    hypr::json("monitors")
        .and_then(|monitors| monitors.as_array().cloned())
        .unwrap_or_default()
        .iter()
        .filter_map(|monitor| {
            let name = monitor.get("name")?.as_str()?.to_owned();
            let model = monitor
                .get("model")
                .and_then(Value::as_str)
                .filter(|model| !model.is_empty())
                .unwrap_or(&name)
                .to_owned();
            Some((format!("{model} ({name})"), name))
        })
        .collect()
}
