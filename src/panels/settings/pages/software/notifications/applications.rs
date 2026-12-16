use gtk4::prelude::*;
use serde_json::Value;
use std::any::Any;
use std::cell::RefCell;
use std::rc::Rc;

use crate::core::i18n::tr;
use crate::core::{config, watch};
use crate::panels::settings::content::{Context, Page};
use crate::services::overlay::notifications::{self, rules};
use crate::ui::widgets::display::text;
use crate::ui::widgets::input::controls::{ComboBox, ConfigSwitch};
use crate::ui::widgets::layout::centered::Centered;

const NOTE_START: i32 = 8;
const NOTE_BOTTOM: i32 = 8;
const CARD_HEIGHT: i32 = 52;
const CARD_START: i32 = 12;
const CARD_END: i32 = 4;
const CARD_SPACING: i32 = 10;
const ICON: i32 = 24;
const URGENCY_WIDTH: i32 = 210;

fn set_member(pointer: &'static str, app_name: &str, is_member: bool) {
    let mut names: Vec<String> = config::value(pointer)
        .and_then(|value| value.as_array().cloned())
        .unwrap_or_default()
        .iter()
        .filter_map(|name| name.as_str().map(str::to_owned))
        .filter(|name| name != app_name)
        .collect();
    if is_member {
        names.push(app_name.to_owned());
    }
    config::store_value(pointer, Value::from(names));
}

pub fn build(context: &Context) -> Rc<Page> {
    let page = Page::new(&context.theme, true);
    let applications_section = page.section("", "");
    let note_label = text::styled(&tr(
        "Pop up off keeps the notifications in the sidebar only; Keep off drops them once their popup ends; Sound off plays no sound for them",
    ));
    text::set_color(&note_label, "colSubtext");
    note_label.set_xalign(0.0);
    note_label.set_wrap(true);
    note_label.set_margin_start(NOTE_START);
    note_label.set_margin_bottom(NOTE_BOTTOM);
    applications_section.append(&note_label);
    let list = gtk4::Box::new(gtk4::Orientation::Vertical, applications_section.spacing());
    applications_section.append(&list);
    let last_apps: RefCell<Option<Vec<String>>> = RefCell::new(None);
    let owned_items: RefCell<Vec<Box<dyn Any>>> = RefCell::new(Vec::new());
    let fill = {
        let page = Rc::downgrade(&page);
        let notification_service = context.services.notifications.clone();
        move || {
            let Some(page) = page.upgrade() else {
                return;
            };
            let apps = notification_service.known_apps();
            if last_apps.borrow().as_ref() == Some(&apps) {
                return;
            }
            while let Some(child) = list.first_child() {
                list.remove(&child);
            }
            let mut items = owned_items.borrow_mut();
            items.clear();
            if apps.is_empty() {
                let empty_label =
                    text::styled(&tr("Apps show up here once they have sent a notification"));
                text::set_color(&empty_label, "colSubtext");
                empty_label.set_xalign(0.0);
                empty_label.set_margin_start(NOTE_START);
                list.append(&empty_label);
            }
            for app_name in &apps {
                list.append(&app_card(&page, app_name, &mut items));
            }
            last_apps.replace(Some(apps));
        }
    };
    fill();
    page.keep(context.services.notifications.subscribe(fill));
    page
}

fn app_card(page: &Page, app_name: &str, owned_items: &mut Vec<Box<dyn Any>>) -> gtk4::Box {
    let card = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    card.add_css_class("settings-row-card");
    let content = gtk4::Box::new(gtk4::Orientation::Horizontal, CARD_SPACING);
    content.set_size_request(-1, CARD_HEIGHT);
    content.set_margin_start(CARD_START);
    content.set_margin_end(CARD_END);
    content.set_hexpand(true);
    let icon = notifications::app_icon_name(app_name);
    let image = if icon.starts_with('/') {
        gtk4::Image::from_file(&icon)
    } else if icon.is_empty() {
        gtk4::Image::from_icon_name("dialog-information")
    } else {
        gtk4::Image::from_icon_name(&icon)
    };
    image.set_pixel_size(ICON);
    content.append(&image);
    let name_label = text::styled(app_name);
    text::set_color(&name_label, "colOnLayer2");
    name_label.set_xalign(0.0);
    name_label.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    let name_box = Centered::filling_width(&name_label);
    name_box.set_hexpand(true);
    content.append(&name_box);
    content.append(&Centered::new(
        &build_urgency_combo(page, app_name, owned_items).button,
    ));
    card.append(&content);
    let controls = gtk4::Box::new(gtk4::Orientation::Horizontal, CARD_SPACING);
    controls.set_homogeneous(true);
    controls.set_margin_start(CARD_START);
    controls.set_margin_end(CARD_END);
    controls.set_margin_bottom(CARD_END);
    for (label, pointer) in [
        (tr("Pop up"), notifications::QUIET_APPS),
        (tr("Keep"), notifications::FORGOTTEN_APPS),
        (tr("Sound"), notifications::SILENT_APPS),
    ] {
        let app = app_name.to_owned();
        let switch = ConfigSwitch::new(&page.theme, "", &label, move |is_on| {
            set_member(pointer, &app, !is_on);
        });
        let app = app_name.to_owned();
        switch.bind(move || !notifications::is_app_listed(pointer, &app));
        controls.append(&switch.button);
        let weak_switch = Rc::downgrade(&switch);
        owned_items.push(Box::new(watch::config(pointer, move || {
            if let Some(switch) = weak_switch.upgrade() {
                switch.refresh();
            }
        })));
        owned_items.push(Box::new(switch));
    }
    card.append(&controls);
    card
}

fn build_urgency_combo(
    page: &Page,
    app_name: &str,
    owned_items: &mut Vec<Box<dyn Any>>,
) -> Rc<ComboBox> {
    let combo = ComboBox::new(&page.theme);
    combo.set_icon("priority_high");
    combo
        .button
        .set_size_request(URGENCY_WIDTH, combo.button.size_request().1);
    combo.button.set_hexpand(false);
    let labels = [
        tr("Default urgency"),
        tr("Low urgency"),
        tr("Normal urgency"),
        tr("Critical urgency"),
    ];
    let show_choice = {
        let combo = Rc::downgrade(&combo);
        let app = app_name.to_owned();
        move || {
            if let Some(combo) = combo.upgrade() {
                let index = rules::load_override(&app).map_or(0, |level| level as usize + 1);
                combo.set_items(&labels, index as i32);
            }
        }
    };
    show_choice();
    owned_items.push(Box::new(watch::config(
        notifications::APP_URGENCY,
        show_choice,
    )));
    let app = app_name.to_owned();
    combo.connect_activated(move |index| {
        let urgency = index.checked_sub(1).map(|level| level as u8);
        rules::store_override(&app, urgency);
    });
    owned_items.push(Box::new(combo.clone()));
    combo
}
