pub mod inputlog;
pub mod inputrules;
mod watcher;

use gtk4::glib;
use gtk4::prelude::*;
use std::cell::Cell;
use std::rc::Rc;

use self::watcher::{Update, Watcher};
use crate::core::i18n::{tr, trf};
use crate::core::tools;
use crate::panels::settings::content::{Context, Page};
use crate::platform::system::mayidopermissions::{self as permissions, ANCHORS, Failure};
use crate::ui::widgets::display::text;
use crate::ui::widgets::input::controls::ComboBox;
use crate::ui::widgets::input::spinbox::SpinBox;

const DEFAULT_ANCHOR: usize = 2;
const MAX_GAP: i64 = 2000;
const GAP_STEP: i64 = 4;
const NOTE_START: i32 = 8;

struct Prompt {
    banner: gtk4::Label,
    watcher: Rc<Watcher>,
    anchor_index: Cell<usize>,
    gap: Cell<(u32, u32)>,
    anchor_combo: Rc<ComboBox>,
    gap_spins: [Rc<SpinBox>; 2],
    is_moving_prompt: Cell<bool>,
    is_position_loaded: Cell<bool>,
    has_pending_move: Cell<bool>,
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

fn show_failure(banner: &gtk4::Label, failure: Option<&Failure>) {
    let message = failure.map(describe_failure).unwrap_or_default();
    banner.set_visible(!message.is_empty());
    banner.set_text(&message);
}

fn prepare(context: &Context, page: &Page) -> Option<(gtk4::Label, Rc<Watcher>)> {
    let notice = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    page.append(&notice);
    if !page.tools_notice(
        &notice,
        &[&tools::MAYIDO],
        &tr("there is nothing to manage here"),
    ) {
        return None;
    }
    notice.set_visible(false);
    let banner = text::styled("");
    text::set_color(&banner, "colError");
    banner.set_xalign(0.0);
    banner.set_wrap(true);
    banner.set_wrap_mode(gtk4::pango::WrapMode::Word);
    banner.set_margin_start(NOTE_START);
    banner.set_visible(false);
    page.append(&banner);
    Some((banner, Watcher::find_or_create(context)))
}

impl Prompt {
    fn show_failure(&self, failure: Option<&Failure>) {
        show_failure(&self.banner, failure);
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
    let Some((banner, watcher)) = prepare(context, &page) else {
        return page;
    };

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

    let links_section = page.section("", "");
    page.link_row(
        &links_section,
        "rule",
        &tr("App rules"),
        &tr("Allow, deny or ask for each app, and see what is allowed now"),
        context.subpage_opener("inputrules"),
    );
    page.link_row(
        &links_section,
        "history",
        &tr("Event log"),
        &tr("What apps asked for and what was decided"),
        context.subpage_opener("inputlog"),
    );

    let panel = Rc::new(Prompt {
        banner,
        watcher: watcher.clone(),
        anchor_index: Cell::new(DEFAULT_ANCHOR),
        gap: Cell::new((0, 0)),
        anchor_combo: anchor_combo.clone(),
        gap_spins: gap_spins.clone(),
        is_moving_prompt: Cell::new(false),
        is_position_loaded: Cell::new(false),
        has_pending_move: Cell::new(false),
    });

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
    watcher.listen({
        let this = Rc::downgrade(&panel);
        move |update| {
            if let (Some(this), Update::Failure(failure)) = (this.upgrade(), update) {
                this.show_failure(Some(failure));
            }
        }
    });
    page.root.connect_map({
        let this = Rc::downgrade(&panel);
        move |_| {
            if let Some(this) = this.upgrade() {
                this.watcher.start();
                this.load_position();
            }
        }
    });
    anchor_combo.set_enabled(false);
    for spin in &gap_spins {
        spin.set_enabled(false);
    }
    page.keep(panel);
    page
}
