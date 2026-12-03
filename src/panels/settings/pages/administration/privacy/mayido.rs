use gtk4::glib;
use gtk4::prelude::*;
use serde_json::Value;
use std::any::Any;
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::{Rc, Weak};

use crate::core::i18n::{tr, trf};
use crate::core::{process, tools};
use crate::panels::settings::content::{Choice, Context, Page, Style};
use crate::platform::system::mayidopermissions::{
    self as permissions, ANCHORS, Apps, Event, Failure, Mode,
};
use crate::ui::theme::pixel_size;
use crate::ui::widgets::display::text;
use crate::ui::widgets::input::controls::ComboBox;
use crate::ui::widgets::input::ripple::RippleButton;
use crate::ui::widgets::input::selection::Selection;
use crate::ui::widgets::input::spinbox::SpinBox;
use crate::ui::widgets::input::textfield::TextField;
use crate::ui::widgets::layout::centered::Centered;
use crate::ui::widgets::layout::row::Row;

const DURATIONS: [Option<&str>; 6] = [
    None,
    Some("10m"),
    Some("30m"),
    Some("1h"),
    Some("8h"),
    Some("1d"),
];
const DEFAULT_ANCHOR: usize = 2;
const MAX_GAP: i64 = 2000;
const GAP_STEP: i64 = 4;
const LOG_LIMIT: usize = 50;
const LIST_SPACING: i32 = 8;
const CARD_SPACING: i32 = 10;
const CARD_PADDING: i32 = 10;
const CARD_START: i32 = 12;
const CARD_END: i32 = 8;
const REMOVE_SIZE: i32 = 32;
const REMOVE_ICON: f64 = 20.0;
const NOTE_START: i32 = 8;
const SECONDS_PER_MINUTE: u64 = 60;
const SECONDS_PER_HOUR: u64 = 3600;

struct Permissions {
    page: Weak<Page>,
    status_label: gtk4::Label,
    rules_list: gtk4::Box,
    grants_list: gtk4::Box,
    log_label: gtk4::Label,
    log_lines: RefCell<VecDeque<String>>,
    duration_index: Cell<usize>,
    anchor_index: Cell<usize>,
    gap: Cell<(u32, u32)>,
    anchor_combo: Rc<ComboBox>,
    gap_spins: [Rc<SpinBox>; 2],
    watch: RefCell<Option<process::Running>>,
    watch_id: Cell<u64>,
    refresh_id: Cell<u64>,
    finished_refresh_id: Cell<u64>,
    is_moving_prompt: Cell<bool>,
    is_position_loaded: Cell<bool>,
    is_shown: Cell<bool>,
    carried_failure: RefCell<Option<Failure>>,
    has_pending_move: Cell<bool>,
    row_items: RefCell<Vec<Box<dyn Any>>>,
}

impl Drop for Permissions {
    fn drop(&mut self) {
        self.stop_watch();
    }
}

fn build_duration_labels() -> Vec<String> {
    vec![
        tr("Until changed"),
        tr("10 minutes"),
        tr("30 minutes"),
        tr("1 hour"),
        tr("8 hours"),
        tr("1 day"),
    ]
}

fn build_anchor_labels() -> Vec<String> {
    vec![
        tr("Top left"),
        tr("Top center"),
        tr("Top right"),
        tr("Center left"),
        tr("Center"),
        tr("Center right"),
        tr("Bottom left"),
        tr("Bottom center"),
        tr("Bottom right"),
    ]
}

fn build_mode_choices() -> Vec<Choice> {
    let choice = |label: &str, icon: &'static str, mode: Mode| Choice {
        label: label.to_owned(),
        icon,
        value: Value::from(mode.wire_name()),
    };
    vec![
        choice(&tr("Allow"), "check_circle", Mode::Allow),
        choice(&tr("Deny"), "block", Mode::Deny),
        choice(&tr("Ask"), "help", Mode::Ask),
    ]
}

fn format_remaining(seconds: u64) -> String {
    if seconds < SECONDS_PER_MINUTE {
        return trf("%1 s", &[&seconds.to_string()]);
    }
    if seconds < SECONDS_PER_HOUR {
        return trf("%1 min", &[&(seconds / SECONDS_PER_MINUTE).to_string()]);
    }
    trf(
        "%1 h %2 min",
        &[
            &(seconds / SECONDS_PER_HOUR).to_string(),
            &(seconds % SECONDS_PER_HOUR / SECONDS_PER_MINUTE).to_string(),
        ],
    )
}

fn describe_failure(failure: &Failure) -> String {
    match failure {
        Failure::NotRunning => {
            tr("The mayido daemon is not running. Start mayidod.service to manage permissions.")
        }
        Failure::Refused(message) => trf("mayido refused the change: %1", &[message]),
        Failure::Other(message) if message.is_empty() => tr("mayido could not be run"),
        Failure::Other(message) => message.clone(),
    }
}

fn describe_event(event: &Event) -> String {
    match event {
        Event::Request { app, kinds } => trf("%1 asked for %2 input", &[app, kinds]),
        Event::Grant { app, choice } => trf("Decision for %1: %2", &[app, choice]),
        Event::Revoke { app, reason } => trf("Revoked %1: %2", &[app, reason]),
        Event::Deny { app, reason } if app.is_empty() => trf("Denied: %1", &[reason]),
        Event::Deny { app, reason } => trf("Denied %1: %2", &[app, reason]),
        Event::Timeout { app } => trf("The prompt for %1 timed out", &[app]),
    }
}

fn append_card(parent: &gtk4::Box, title: &str, subtitle: &str) -> Row {
    let card = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    card.add_css_class("settings-row-card");
    let content = gtk4::Box::new(gtk4::Orientation::Vertical, CARD_SPACING);
    content.set_margin_start(CARD_START);
    content.set_margin_end(CARD_END);
    content.set_margin_top(CARD_PADDING);
    content.set_margin_bottom(CARD_PADDING);
    let header = Row::new(CARD_SPACING);
    let lines = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    lines.set_hexpand(true);
    lines.set_valign(gtk4::Align::Center);
    let title_label = text::styled(title);
    text::set_color(&title_label, "colOnLayer2");
    title_label.set_xalign(0.0);
    title_label.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    lines.append(&Centered::filling_width(&title_label));
    let subtitle_label = text::styled_sized(subtitle, pixel_size::SMALLER);
    text::set_color(&subtitle_label, "colSubtext");
    subtitle_label.set_xalign(0.0);
    subtitle_label.set_ellipsize(gtk4::pango::EllipsizeMode::Middle);
    lines.append(&Centered::filling_width(&subtitle_label));
    header.append(&lines);
    content.append(&header);
    card.append(&content);
    parent.append(&card);
    header
}

fn append_note(parent: &gtk4::Box, message: &str) {
    let label = text::styled(message);
    text::set_color(&label, "colSubtext");
    label.set_xalign(0.0);
    label.set_margin_start(NOTE_START);
    parent.append(&label);
}

fn clear(list: &gtk4::Box) {
    while let Some(child) = list.first_child() {
        list.remove(&child);
    }
}

impl Permissions {
    fn show_failure(&self, failure: Option<&Failure>) {
        let message = failure.map(describe_failure).unwrap_or_default();
        self.status_label.set_visible(!message.is_empty());
        self.status_label.set_text(&message);
    }

    fn duration(&self) -> Option<&'static str> {
        DURATIONS[self.duration_index.get()]
    }

    fn submit(self: &Rc<Self>, arguments: Vec<String>, on_success: impl FnOnce() + 'static) {
        let this = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let arguments: Vec<&str> = arguments.iter().map(String::as_str).collect();
            let failure = permissions::run(&arguments).await.err();
            let Some(this) = this.upgrade() else {
                return;
            };
            if failure.is_none() {
                on_success();
            }
            this.refresh(failure);
        });
    }

    fn set_rule(self: &Rc<Self>, app: &str, mode: Mode, on_success: impl FnOnce() + 'static) {
        self.submit(
            permissions::set_rule_arguments(app, mode, self.duration()),
            on_success,
        );
    }

    fn move_prompt(self: &Rc<Self>) {
        if self.is_moving_prompt.replace(true) {
            self.has_pending_move.set(true);
            return;
        }
        let (gap_x, gap_y) = self.gap.get();
        let arguments =
            permissions::move_prompt_arguments(ANCHORS[self.anchor_index.get()], gap_x, gap_y);
        let this = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let arguments: Vec<&str> = arguments.iter().map(String::as_str).collect();
            let failure = permissions::run(&arguments).await.err();
            let Some(this) = this.upgrade() else {
                return;
            };
            let has_pending_move = this.has_pending_move.replace(false);
            if failure.is_some() {
                this.show_failure(failure.as_ref());
                if !has_pending_move {
                    this.is_position_loaded.set(false);
                    this.load_position();
                }
            }
            this.is_moving_prompt.set(false);
            if has_pending_move {
                this.move_prompt();
            }
        });
    }

    fn refresh(self: &Rc<Self>, earlier_failure: Option<Failure>) {
        let id = self.refresh_id.get() + 1;
        self.refresh_id.set(id);
        let this = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let result = permissions::run(&["apps"]).await.and_then(|stdout| {
                permissions::parse_apps(&stdout).ok_or_else(|| {
                    Failure::Other(tr("mayido sent a reply the shell does not understand"))
                })
            });
            let Some(this) = this.upgrade() else {
                return;
            };
            if this.refresh_id.get() != id {
                if earlier_failure.is_none() {
                    return;
                }
                if this.finished_refresh_id.get() == this.refresh_id.get() {
                    this.show_failure(earlier_failure.as_ref());
                } else {
                    this.carried_failure.replace(earlier_failure);
                }
                return;
            }
            this.finished_refresh_id.set(id);
            let earlier_failure = earlier_failure.or_else(|| this.carried_failure.take());
            let (apps, failure) = match result {
                Ok(apps) => (Some(apps), None),
                Err(failure) => (None, Some(failure)),
            };
            if apps.is_some() && this.is_shown.get() {
                this.start_watch();
            }
            this.fill(apps.as_ref());
            this.show_failure(earlier_failure.or(failure).as_ref());
        });
    }

    fn fill(self: &Rc<Self>, apps: Option<&Apps>) {
        let Some(page) = self.page.upgrade() else {
            return;
        };
        clear(&self.rules_list);
        clear(&self.grants_list);
        let mut row_items: Vec<Box<dyn Any>> = Vec::new();
        let Some(apps) = apps else {
            self.row_items.replace(row_items);
            return;
        };
        if apps.rules.is_empty() {
            append_note(&self.rules_list, &tr("No rules yet"));
        }
        for rule in &apps.rules {
            row_items.extend(self.build_rule_card(&page, rule));
        }
        if apps.grants.is_empty() {
            append_note(&self.grants_list, &tr("Nothing is allowed right now"));
        }
        for grant in &apps.grants {
            let lifetime = match (grant.expires_in_secs, grant.is_session_bound) {
                (Some(seconds), _) => trf("%1 left", &[&format_remaining(seconds)]),
                (None, true) => tr("Until the session closes"),
                (None, false) => tr("Until the process exits"),
            };
            let title = format!(
                "{}[{}]",
                permissions::extract_app_name(&grant.key),
                grant.pid
            );
            append_card(
                &self.grants_list,
                &title,
                &format!("{} · {lifetime}", grant.key),
            );
        }
        self.row_items.replace(row_items);
    }

    fn build_rule_card(
        self: &Rc<Self>,
        page: &Page,
        rule: &permissions::Rule,
    ) -> Vec<Box<dyn Any>> {
        let subtitle = match rule.expires_in_secs {
            Some(seconds) => trf("%1 · %2 left", &[&rule.key, &format_remaining(seconds)]),
            None => rule.key.clone(),
        };
        let header = append_card(
            &self.rules_list,
            &permissions::extract_app_name(&rule.key),
            &subtitle,
        );
        let forget_button = RippleButton::new(&page.theme);
        forget_button.set_radius(REMOVE_SIZE as f64 / 2.0);
        forget_button.set_size_request(REMOVE_SIZE, REMOVE_SIZE);
        forget_button.set_valign(gtk4::Align::Center);
        let symbol = text::symbol("delete", REMOVE_ICON);
        text::set_color(&symbol, "colOnLayer2");
        forget_button.set_content(&Centered::integral(&symbol), 0, 0);
        forget_button.connect_clicked({
            let this = Rc::downgrade(self);
            let key = rule.key.clone();
            move |_| {
                if let Some(this) = this.upgrade() {
                    this.submit(permissions::forget_rule_arguments(&key), || {});
                }
            }
        });
        let tip = page.unkept_tip(&forget_button, &tr("Forget"));
        header.append(&forget_button);
        let selection = self.build_mode_selection(page, rule.key.clone());
        selection.set_current(&Value::from(rule.mode.wire_name()));
        if let Some(content) = header.parent().and_downcast::<gtk4::Box>() {
            content.append(&selection.root);
        }
        vec![Box::new(tip), Box::new(selection)]
    }

    fn build_mode_selection(self: &Rc<Self>, page: &Page, key: String) -> Rc<Selection> {
        let this = Rc::downgrade(self);
        Selection::new(&page.theme, build_mode_choices(), move |value| {
            let Some(mode) = value.as_str().and_then(Mode::parse) else {
                return;
            };
            if let Some(this) = this.upgrade() {
                this.set_rule(&key, mode, || {});
            }
        })
    }

    fn append_log(&self, line: &str) {
        let time = glib::DateTime::now_local()
            .ok()
            .and_then(|time| time.format("%H:%M:%S").ok())
            .unwrap_or_default();
        let mut lines = self.log_lines.borrow_mut();
        lines.push_front(format!("{time}  {line}"));
        lines.truncate(LOG_LIMIT);
        let joined: Vec<&str> = lines.iter().map(String::as_str).collect();
        self.log_label.set_text(&joined.join("\n"));
    }

    fn start_watch(self: &Rc<Self>) {
        if self.watch.borrow().is_some() {
            return;
        }
        let Some(mut running) = process::start(permissions::build_watch_command()) else {
            self.show_failure(Some(&Failure::Other(String::new())));
            return;
        };
        let Some(stdout) = running.child.stdout.take() else {
            running.stop();
            self.show_failure(Some(&Failure::Other(String::new())));
            return;
        };
        let id = self.watch_id.get() + 1;
        self.watch_id.set(id);
        let this = Rc::downgrade(self);
        process::lines(stdout, move |line| {
            if let Some(this) = this.upgrade() {
                this.receive(id, line);
            }
        });
        self.watch.replace(Some(running));
    }

    fn stop_watch(&self) {
        self.watch_id.set(self.watch_id.get() + 1);
        if let Some(mut running) = self.watch.take() {
            running.stop();
        }
    }

    fn receive(self: &Rc<Self>, id: u64, line: Option<&str>) {
        if self.watch_id.get() != id {
            return;
        }
        let Some(line) = line else {
            if self.watch.take().is_some() {
                self.append_log(&tr("The event stream ended"));
            }
            return;
        };
        if let Some(event) = permissions::parse_event(line) {
            self.append_log(&describe_event(&event));
            if event.is_grant_change() {
                self.refresh(None);
            }
            return;
        }
        if let Some(failure) = permissions::parse_failure(line) {
            self.show_failure(Some(&failure));
        }
    }

    fn show_position(&self, position: &permissions::Position) {
        let anchor_index = ANCHORS
            .iter()
            .position(|anchor| *anchor == position.anchor)
            .unwrap_or(DEFAULT_ANCHOR);
        self.is_position_loaded.set(true);
        self.anchor_combo.set_enabled(true);
        for spin in &self.gap_spins {
            spin.set_enabled(true);
        }
        self.anchor_index.set(anchor_index);
        self.gap.set((position.gap_x, position.gap_y));
        self.anchor_combo
            .set_items(&build_anchor_labels(), anchor_index as i32);
        self.gap_spins[0].set_value(i64::from(position.gap_x));
        self.gap_spins[1].set_value(i64::from(position.gap_y));
    }

    fn load_position(self: &Rc<Self>) {
        if self.is_position_loaded.get() {
            return;
        }
        let this = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let result = permissions::run(&["prompt", "position"]).await;
            let Some(this) = this.upgrade() else {
                return;
            };
            match result {
                Ok(stdout) => {
                    if let Some(position) = permissions::parse_position(&stdout) {
                        this.show_position(&position);
                    }
                }
                Err(failure) => this.show_failure(Some(&failure)),
            }
        });
    }
}

pub fn build(context: &Context) -> Rc<Page> {
    let page = Page::new(&context.theme, true);
    let status_section = page.section("admin_panel_settings", &tr("Input Permissions"));
    if !page.tools_notice(
        &status_section,
        &[&tools::MAYIDO],
        &tr("there is nothing to manage here"),
    ) {
        return page;
    }
    let status_label = text::styled("");
    text::set_color(&status_label, "colError");
    status_label.set_xalign(0.0);
    status_label.set_wrap(true);
    status_label.set_wrap_mode(gtk4::pango::WrapMode::Word);
    status_label.set_margin_start(NOTE_START);
    status_label.set_visible(false);
    status_section.append(&status_label);

    let rules_section = page.section("rule", &tr("App rules"));
    let duration_combo = page.combo_row(&rules_section, "timer", &tr("Rule duration"));
    duration_combo.set_items(&build_duration_labels(), 0);
    page.tip(
        &duration_combo.button,
        &tr("How long the next Allow, Deny or Ask lasts before the app is asked again"),
    );
    let rules_list = gtk4::Box::new(gtk4::Orientation::Vertical, LIST_SPACING);
    rules_section.append(&rules_list);
    let add_section = page.subsection(
        &rules_section,
        &tr("Add a rule"),
        &tr("An app's file name or the full path of its program"),
    );
    let new_app_field = TextField::new(&page.theme, Style::Outlined, &tr("App"));
    new_app_field.root.set_hexpand(true);
    add_section.append(&new_app_field.root);
    page.keep(new_app_field.clone());

    let grants_section = page.section("lock_open", &tr("Live grants"));
    let grants_list = gtk4::Box::new(gtk4::Orientation::Vertical, LIST_SPACING);
    grants_section.append(&grants_list);

    let prompt_section = page.section("pip", &tr("Prompt window"));
    let anchor_combo = page.combo_row(&prompt_section, "open_with", &tr("Position"));
    anchor_combo.set_items(&build_anchor_labels(), DEFAULT_ANCHOR as i32);
    let gap_spins = [
        SpinBox::new(&page.theme, 0, MAX_GAP, GAP_STEP, 0),
        SpinBox::new(&page.theme, 0, MAX_GAP, GAP_STEP, 0),
    ];
    page.spin_row(
        &prompt_section,
        "swap_horiz",
        &tr("Horizontal gap (px)"),
        &gap_spins[0],
    );
    page.spin_row(
        &prompt_section,
        "swap_vert",
        &tr("Vertical gap (px)"),
        &gap_spins[1],
    );

    let log_section = page.section("history", &tr("Event log"));
    let log_label = text::styled(&tr("No events yet"));
    text::set_color(&log_label, "colSubtext");
    log_label.set_xalign(0.0);
    log_label.set_wrap(true);
    log_label.set_selectable(true);
    log_label.set_margin_start(NOTE_START);
    log_section.append(&log_label);

    let panel = Rc::new(Permissions {
        page: Rc::downgrade(&page),
        status_label,
        rules_list,
        grants_list,
        log_label,
        log_lines: RefCell::new(VecDeque::new()),
        duration_index: Cell::new(0),
        anchor_index: Cell::new(DEFAULT_ANCHOR),
        gap: Cell::new((0, 0)),
        anchor_combo: anchor_combo.clone(),
        gap_spins: gap_spins.clone(),
        watch: RefCell::new(None),
        watch_id: Cell::new(0),
        refresh_id: Cell::new(0),
        finished_refresh_id: Cell::new(0),
        is_moving_prompt: Cell::new(false),
        is_position_loaded: Cell::new(false),
        is_shown: Cell::new(false),
        carried_failure: RefCell::new(None),
        has_pending_move: Cell::new(false),
        row_items: RefCell::new(Vec::new()),
    });

    duration_combo.connect_activated({
        let this = Rc::downgrade(&panel);
        move |index| {
            if let Some(this) = this.upgrade() {
                this.duration_index.set(index.min(DURATIONS.len() - 1));
            }
        }
    });
    let add_selection = Selection::new(&page.theme, build_mode_choices(), {
        let this = Rc::downgrade(&panel);
        let field = Rc::downgrade(&new_app_field);
        move |value| {
            let (Some(this), Some(field)) = (this.upgrade(), field.upgrade()) else {
                return;
            };
            let app = field.text().trim().to_owned();
            if app.is_empty() {
                this.show_failure(Some(&Failure::Other(tr("Enter an app name or path first"))));
                return;
            }
            if let Some(mode) = value.as_str().and_then(Mode::parse) {
                this.set_rule(&app, mode, move || field.set_text(""));
            }
        }
    });
    add_section.append(&add_selection.root);
    page.keep(add_selection);

    let (revoke_button, _) = page.action_row_with_button(
        &grants_section,
        "link_off",
        &tr("Revoke all"),
        &tr("Drops every live grant and closes all sessions"),
        {
            let this = Rc::downgrade(&panel);
            move || {
                if let Some(this) = this.upgrade() {
                    this.submit(vec!["revoke".to_owned(), "--all".to_owned()], || {});
                }
            }
        },
    );
    revoke_button.set_hexpand(true);

    anchor_combo.connect_activated({
        let this = Rc::downgrade(&panel);
        move |index| {
            if let Some(this) = this.upgrade() {
                this.anchor_index.set(index.min(ANCHORS.len() - 1));
                this.move_prompt();
            }
        }
    });
    for (axis, spin) in gap_spins.iter().enumerate() {
        let this = Rc::downgrade(&panel);
        spin.connect_changed(move |value| {
            let Some(this) = this.upgrade() else {
                return;
            };
            let value = u32::try_from(value).unwrap_or_default();
            let (gap_x, gap_y) = this.gap.get();
            this.gap.set(if axis == 0 {
                (value, gap_y)
            } else {
                (gap_x, value)
            });
            this.move_prompt();
        });
    }

    page.root.connect_map({
        let this = Rc::downgrade(&panel);
        move |_| {
            if let Some(this) = this.upgrade() {
                this.is_shown.set(true);
                this.start_watch();
                this.load_position();
                this.refresh(None);
            }
        }
    });
    page.root.connect_unmap({
        let this = Rc::downgrade(&panel);
        move |_| {
            if let Some(this) = this.upgrade() {
                this.is_shown.set(false);
                this.stop_watch();
            }
        }
    });
    anchor_combo.set_enabled(false);
    for spin in &gap_spins {
        spin.set_enabled(false);
    }
    page.action_row_with_button(&status_section, "refresh", &tr("Refresh"), "", {
        let this = Rc::downgrade(&panel);
        move || {
            if let Some(this) = this.upgrade() {
                this.load_position();
                this.refresh(None);
            }
        }
    });
    page.keep(panel);
    page
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_lifetime_counts_in_the_largest_unit_that_fits() {
        assert_eq!(format_remaining(45), "45 s");
        assert_eq!(format_remaining(600), "10 min");
        assert_eq!(format_remaining(3900), "1 h 5 min");
    }
}
