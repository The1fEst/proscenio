use gtk4::gdk::RGBA;
use gtk4::prelude::*;
use gtk4::{gio, glib, graphene, gsk};
use std::any::Any;
use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use crate::core::i18n::{tr, trf};
use crate::panels::settings::content::{Context, Page, Style};
use crate::services::session::agenda::Agenda;
use crate::services::session::agenda::calendars::{Entry, Kind, parse_web_address};
use crate::ui::theme::pixel_size;
use crate::ui::widgets::display::paint::Paint;
use crate::ui::widgets::display::text;
use crate::ui::widgets::input::controls::Switch;
use crate::ui::widgets::input::ripple::RippleButton;
use crate::ui::widgets::input::textfield::TextField;
use crate::ui::widgets::layout::centered::Centered;
use crate::ui::widgets::layout::row::Row;
use crate::ui::widgets::overlay::windowdialog::{self, Place, WindowDialog};

const NOTE_START: i32 = 8;
const CARD_HEIGHT: i32 = 56;
const CARD_START: i32 = 12;
const CARD_END: i32 = 8;
const CARD_SPACING: i32 = 10;
const SWATCH_SIZE: i32 = 16;
const REMOVE_SIZE: i32 = 32;
const REMOVE_ICON: f64 = 20.0;
const BUTTON_TOP: i32 = 4;
const DIALOG_WIDTH: f64 = 420.0;

type DialogPresenter = Rc<dyn Fn(Rc<WindowDialog>)>;

struct CalendarManager {
    page: Weak<Page>,
    agenda: Rc<Agenda>,
    dialog_presenter: DialogPresenter,
    notice: gtk4::Box,
    list: gtk4::Box,
    add_button: RippleButton,
    status_label: gtk4::Label,
    row_items: RefCell<Vec<Box<dyn Any>>>,
    reload_generation: Cell<u64>,
    shown_entries: RefCell<Option<Vec<Entry>>>,
    _registry_watch: Option<gio::SignalSubscription>,
}

impl CalendarManager {
    fn run(self: &Rc<Self>, call: impl Future<Output = Result<(), String>> + 'static) {
        let manager = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let result = call.await;
            if let Some(manager) = manager.upgrade() {
                let message = result.err().unwrap_or_default();
                manager.shown_entries.replace(None);
                manager.status_label.set_visible(!message.is_empty());
                manager.status_label.set_text(&message);
                manager.reload();
            }
        });
    }

    fn reload(self: &Rc<Self>) {
        let manager = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let Some(manager) = manager.upgrade() else {
                return;
            };
            let generation = manager.reload_generation.get() + 1;
            manager.reload_generation.set(generation);
            let entries = manager.agenda.read_calendars().await;
            let Some(page) = manager.page.upgrade() else {
                return;
            };
            if manager.reload_generation.get() != generation {
                return;
            }
            manager.notice.set_visible(entries.is_none());
            manager.add_button.set_sensitive(entries.is_some());
            let entries = entries.unwrap_or_default();
            if manager.shown_entries.borrow().as_ref() == Some(&entries) {
                return;
            }
            manager.shown_entries.replace(Some(entries.clone()));
            while let Some(child) = manager.list.first_child() {
                manager.list.remove(&child);
            }
            let mut row_items: Vec<Box<dyn Any>> = Vec::new();
            for entry in entries {
                row_items.extend(manager.build_card(&page, &entry));
            }
            manager.row_items.replace(row_items);
        });
    }

    fn build_card(self: &Rc<Self>, page: &Page, entry: &Entry) -> Vec<Box<dyn Any>> {
        let card = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
        card.add_css_class("settings-row-card");
        card.set_size_request(-1, CARD_HEIGHT);
        let content = Row::new(CARD_SPACING);
        content.set_margin_start(CARD_START);
        content.set_margin_end(CARD_END);
        content.set_hexpand(true);

        let color = entry
            .color
            .as_deref()
            .and_then(|color| RGBA::parse(color).ok());
        let theme = page.theme.clone();
        let swatch = Paint::new(move |snapshot, width, height| {
            let color = color.unwrap_or_else(|| theme.borrow().colors.col_primary);
            let bounds = graphene::Rect::new(0.0, 0.0, width, height);
            snapshot.push_rounded_clip(&gsk::RoundedRect::from_rect(
                bounds,
                width.min(height) / 2.0,
            ));
            snapshot.append_color(&color, &bounds);
            snapshot.pop();
        });
        swatch.set_size_request(SWATCH_SIZE, SWATCH_SIZE);
        swatch.set_valign(gtk4::Align::Center);
        content.append(&swatch);

        let lines = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        lines.set_hexpand(true);
        lines.set_valign(gtk4::Align::Center);
        let name_label = text::styled(&entry.name);
        text::set_color(&name_label, "colOnLayer2");
        name_label.set_xalign(0.0);
        name_label.set_ellipsize(gtk4::pango::EllipsizeMode::End);
        lines.append(&Centered::filling_width(&name_label));
        let kind = describe_kind(&entry.kind);
        let kind_label = text::styled_sized(
            &if entry.is_enabled {
                kind
            } else {
                format!("{kind} · {}", tr("Disabled"))
            },
            pixel_size::SMALLER,
        );
        text::set_color(&kind_label, "colSubtext");
        kind_label.set_xalign(0.0);
        lines.append(&Centered::filling_width(&kind_label));
        content.append(&lines);

        let switch = Switch::new(&page.theme);
        switch.set(entry.is_selected);
        switch
            .area
            .set_sensitive(entry.is_writable && entry.is_enabled);
        switch.connect_clicked({
            let manager = Rc::downgrade(self);
            let (uid, is_selected) = (entry.uid.clone(), entry.is_selected);
            let area = switch.area.downgrade();
            move || {
                if let Some(area) = area.upgrade() {
                    area.set_sensitive(false);
                }
                if let Some(manager) = manager.upgrade() {
                    let agenda = manager.agenda.clone();
                    let uid = uid.clone();
                    manager
                        .run(async move { agenda.set_calendar_selected(&uid, !is_selected).await });
                }
            }
        });
        content.append(&switch.area);

        let mut row_items: Vec<Box<dyn Any>> = vec![Box::new(switch)];
        if entry.is_removable {
            let remove_button = RippleButton::new(&page.theme);
            remove_button.set_radius(REMOVE_SIZE as f64 / 2.0);
            remove_button.set_size_request(REMOVE_SIZE, REMOVE_SIZE);
            remove_button.set_valign(gtk4::Align::Center);
            let symbol = text::symbol("remove", REMOVE_ICON);
            text::set_color(&symbol, "colOnLayer2");
            remove_button.set_content(&Centered::integral(&symbol), 0, 0);
            remove_button.connect_clicked({
                let manager = Rc::downgrade(self);
                let (uid, name) = (entry.uid.clone(), entry.name.clone());
                move |_| {
                    if let Some(manager) = manager.upgrade() {
                        manager.confirm_removal(&uid, &name);
                    }
                }
            });
            row_items.push(Box::new(page.unkept_tip(&remove_button, &tr("Remove"))));
            content.append(&remove_button);
        }
        card.append(&content);
        self.list.append(&card);
        row_items
    }

    fn confirm_removal(self: &Rc<Self>, uid: &str, name: &str) {
        let Some(page) = self.page.upgrade() else {
            return;
        };
        let theme = &page.theme;
        let dialog = WindowDialog::new(theme, None);
        dialog.set_background_width(DIALOG_WIDTH);
        dialog
            .column
            .add(&windowdialog::title(&tr("Remove calendar")), Place::wide());
        let question = text::styled(&trf(
            "Remove “%1” and its events from this computer?",
            &[name],
        ));
        text::set_color(&question, "colOnLayer3");
        question.set_xalign(0.0);
        question.set_wrap(true);
        dialog.column.add(&question, Place::wide());
        let (buttons, place) = windowdialog::button_row();
        buttons.append(&windowdialog::spacer());
        let cancel_button = windowdialog::button(theme, &tr("Cancel"));
        cancel_button.connect_clicked({
            let dialog = Rc::downgrade(&dialog);
            move |_| {
                if let Some(dialog) = dialog.upgrade() {
                    dialog.dismiss();
                }
            }
        });
        buttons.append(&cancel_button);
        let remove_button = windowdialog::button(theme, &tr("Remove"));
        remove_button.connect_clicked({
            let dialog = Rc::downgrade(&dialog);
            let manager = Rc::downgrade(self);
            let uid = uid.to_owned();
            move |_| {
                let (Some(dialog), Some(manager)) = (dialog.upgrade(), manager.upgrade()) else {
                    return;
                };
                dialog.dismiss();
                let agenda = manager.agenda.clone();
                let uid = uid.clone();
                manager.run(async move { agenda.remove_calendar(&uid).await });
            }
        });
        buttons.append(&remove_button);
        dialog.column.add(&buttons, place);
        (self.dialog_presenter)(dialog);
    }

    fn add_web_calendar(self: &Rc<Self>) {
        let Some(page) = self.page.upgrade() else {
            return;
        };
        let theme = &page.theme;
        let dialog = WindowDialog::new(theme, None);
        dialog.set_background_width(DIALOG_WIDTH);
        dialog.column.add(
            &windowdialog::title(&tr("Add a web calendar")),
            Place::wide(),
        );
        let explanation = text::styled_sized(
            &tr(
                "In Google Calendar, use the secret address in iCal format from the calendar's settings",
            ),
            pixel_size::SMALLER,
        );
        text::set_color(&explanation, "colSubtext");
        explanation.set_xalign(0.0);
        explanation.set_wrap(true);
        dialog.column.add(&explanation, Place::wide());
        let name_field = TextField::new(theme, Style::Outlined, &tr("Name"));
        dialog.column.add(&name_field.root, Place::wide());
        let address_field = TextField::new(
            theme,
            Style::Outlined,
            &tr("Address (https:// or webcal://)"),
        );
        dialog.column.add(&address_field.root, Place::wide());
        let (buttons, place) = windowdialog::button_row();
        buttons.append(&windowdialog::spacer());
        let cancel_button = windowdialog::button(theme, &tr("Cancel"));
        cancel_button.connect_clicked({
            let dialog = Rc::downgrade(&dialog);
            move |_| {
                if let Some(dialog) = dialog.upgrade() {
                    dialog.dismiss();
                }
            }
        });
        buttons.append(&cancel_button);
        let add_button = windowdialog::button(theme, &tr("Add"));
        add_button.set_sensitive(false);
        let on_submit: Rc<dyn Fn()> = Rc::new({
            let dialog = Rc::downgrade(&dialog);
            let manager = Rc::downgrade(self);
            let (name_field, address_field) =
                (Rc::downgrade(&name_field), Rc::downgrade(&address_field));
            move || {
                let (Some(dialog), Some(manager), Some(name_field), Some(address_field)) = (
                    dialog.upgrade(),
                    manager.upgrade(),
                    name_field.upgrade(),
                    address_field.upgrade(),
                ) else {
                    return;
                };
                let name = name_field.text().trim().to_owned();
                let Some(address) = parse_web_address(&address_field.text()) else {
                    return;
                };
                if name.is_empty() {
                    return;
                }
                dialog.dismiss();
                let agenda = manager.agenda.clone();
                manager.run(async move { agenda.add_web_calendar(&name, &address).await });
            }
        });
        add_button.connect_clicked({
            let on_submit = on_submit.clone();
            move |_| on_submit()
        });
        buttons.append(&add_button);
        dialog.column.add(&buttons, place);
        let on_input_changed = Rc::new({
            let add_button = add_button.clone();
            let (name_field, address_field) =
                (Rc::downgrade(&name_field), Rc::downgrade(&address_field));
            move || {
                let (Some(name_field), Some(address_field)) =
                    (name_field.upgrade(), address_field.upgrade())
                else {
                    return;
                };
                add_button.set_sensitive(
                    !name_field.text().trim().is_empty()
                        && parse_web_address(&address_field.text()).is_some(),
                );
            }
        });
        for field in [&name_field, &address_field] {
            let on_input_changed = on_input_changed.clone();
            field.connect_changed(move || on_input_changed());
            let on_submit = on_submit.clone();
            field.connect_accepted(move || on_submit());
        }
        glib::idle_add_local_once({
            let name_field = Rc::downgrade(&name_field);
            move || {
                if let Some(name_field) = name_field.upgrade() {
                    name_field.grab_focus();
                }
            }
        });
        dialog.keep(name_field);
        dialog.keep(address_field);
        (self.dialog_presenter)(dialog);
    }
}

fn describe_kind(kind: &Kind) -> String {
    match kind {
        Kind::Local => tr("Local"),
        Kind::Web => tr("Web"),
        Kind::CalDav => "CalDAV".to_owned(),
        Kind::Contacts => tr("Contacts"),
        Kind::Weather => tr("Weather"),
        Kind::Other(name) => name.clone(),
    }
}

pub fn build(context: &Context) -> Rc<Page> {
    let page = Page::new(&context.theme, true);
    let section = page.section("calendar_month", &tr("Calendars"));
    let notice = page.notice(
        &section,
        "info",
        &tr("Evolution Data Server is not available"),
    );
    notice.set_visible(false);
    let list = gtk4::Box::new(gtk4::Orientation::Vertical, 4);
    section.append(&list);
    let status_label = text::styled("");
    text::set_color(&status_label, "colError");
    status_label.set_xalign(0.0);
    status_label.set_wrap(true);
    status_label.set_margin_start(NOTE_START);
    status_label.set_visible(false);

    let manager = Rc::new_cyclic(|manager: &Weak<CalendarManager>| {
        let (add_button, _) = page.icon_button("add_link", true, &tr("Add web calendar…"), {
            let manager = manager.clone();
            move || {
                if let Some(manager) = manager.upgrade() {
                    manager.add_web_calendar();
                }
            }
        });
        add_button.set_margin_top(BUTTON_TOP);
        add_button.set_sensitive(false);
        let agenda = context.services.agenda.clone();
        let registry_watch = agenda.watch_calendars({
            let manager = manager.clone();
            move || {
                if let Some(manager) = manager.upgrade() {
                    manager.reload();
                }
            }
        });
        CalendarManager {
            page: Rc::downgrade(&page),
            agenda,
            dialog_presenter: Rc::new(context.dialog_presenter()),
            notice,
            list,
            add_button,
            status_label: status_label.clone(),
            row_items: RefCell::new(Vec::new()),
            reload_generation: Cell::new(0),
            shown_entries: RefCell::new(None),
            _registry_watch: registry_watch,
        }
    });
    section.append(&manager.add_button);
    section.append(&status_label);
    manager.reload();
    page.keep(manager);
    page
}
