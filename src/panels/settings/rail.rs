use gtk4::glib;
use gtk4::graphene;
use gtk4::gsk;
use gtk4::prelude::*;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use crate::core::i18n::tr;
use crate::core::{config, process};
use crate::panels::settings::index::{Hit, Index};
use crate::panels::settings::pages::PAGES;
use crate::panels::settings::segment::{self, Position, Segment};
use crate::ui::anim::{EXPRESSIVE_EFFECTS, Tween};
use crate::ui::theme::{GROUP_TINT_COUNT, SharedTheme, pixel_size, rounding};
use crate::ui::widgets::display::paint::Paint;
use crate::ui::widgets::display::text;
use crate::ui::widgets::input::ripple::{Look, RippleButton};
use crate::ui::widgets::input::textfield::{Style, TextField};
use crate::ui::widgets::layout::centered::Centered;
use crate::ui::widgets::layout::fixedwidth::FixedWidth;
use crate::ui::widgets::overlay::tooltip::{self, Tooltip};

const BASE: i32 = 56;
const GROUP_SPACING: i32 = 12;
const ICON_TILE_SIZE: i32 = 36;
const ICON_TILE_RADIUS: f32 = 10.0;
const LABEL_INSET: i32 = 6;
const LABEL_GAP: i32 = 16;
const MIN_WIDTH: i32 = 230;
const SPACING: i32 = 10;
const TOGGLE_SIZE: i32 = 40;
const TOGGLE_MARGIN: i32 = 8;
const TOGGLE_ICON: f64 = 24.0;
const FAB_RADIUS: f64 = 16.0;
const FAB_ICON: f64 = 26.0;
const FAB_TEXT_GAP: i32 = 5;
const FIELD_MARGIN: i32 = 4;
const TAB_ICON: f64 = 24.0;
const TAB_TEXT: i32 = 14;
const WIDTH_MILLIS: f64 = 200.0;
const COPY_NOTICE_DURATION: Duration = Duration::from_millis(1500);
const EXPAND_ABOVE_WIDTH: i32 = 900;
const RESULT_LIMIT: usize = 60;
const RESULT_PADDING: i32 = 12;
const RESULT_HEIGHT: i32 = 48;

type Selected = Rc<dyn Fn(usize)>;
type Found = Rc<dyn Fn(&Hit)>;

const FAB: Look = Look {
    background: |theme| theme.colors.col_primary_container,
    hover: |theme| theme.colors.col_primary_container_hover,
    toggled: |theme| theme.colors.col_primary_container,
    toggled_hover: |theme| theme.colors.col_primary_container_hover,
    ripple: |theme| theme.colors.col_primary_container_active,
    ripple_toggled: |theme| theme.colors.col_primary_container_active,
};

struct Tab {
    page: usize,
    segment: Rc<Segment>,
    icon: gtk4::Label,
    label: gtk4::Label,
    visual_width: i32,
    last_fill: Cell<f64>,
    is_expanded: Cell<bool>,
    tip: Rc<Tooltip>,
}

pub struct Rail {
    pub root: FixedWidth,
    theme: SharedTheme,
    is_expanded: Cell<bool>,
    has_user_choice: Cell<bool>,
    width: Cell<Tween>,
    is_ticking: Cell<bool>,
    toggle_icon: gtk4::Label,
    toggle_icon_holder: Centered,
    fab: RippleButton,
    fab_icon: gtk4::Label,
    fab_text: gtk4::Label,
    copy_notice_timer: RefCell<Option<glib::SourceId>>,
    search: Rc<TextField>,
    scroller: gtk4::ScrolledWindow,
    list: gtk4::Box,
    results_scroller: gtk4::ScrolledWindow,
    results: gtk4::Box,
    result_segments: RefCell<Vec<Rc<Segment>>>,
    hits: RefCell<Vec<Hit>>,
    index: RefCell<Option<Index>>,
    tabs: Vec<Rc<Tab>>,
    current_page: Cell<usize>,
    should_reveal_current: Cell<bool>,
    on_selected: RefCell<Option<Selected>>,
    on_found: RefCell<Option<Found>>,
    _tips: Vec<Rc<Tooltip>>,
}

impl Rail {
    pub fn new(theme: &SharedTheme) -> Rc<Self> {
        let column = gtk4::Box::new(gtk4::Orientation::Vertical, SPACING);

        let toggle_button = RippleButton::new(theme);
        toggle_button.set_radius(rounding::FULL as f64);
        toggle_button.set_size_request(TOGGLE_SIZE, TOGGLE_SIZE);
        toggle_button.set_halign(gtk4::Align::Start);
        toggle_button.set_margin_start(TOGGLE_MARGIN);
        let toggle_icon = text::symbol("menu_open", TOGGLE_ICON);
        text::set_color(&toggle_icon, "colOnLayer1");
        let toggle_icon_holder = Centered::new(&toggle_icon);
        toggle_button.set_content(&toggle_icon_holder, 0, 0);
        column.append(&toggle_button);

        let fab = RippleButton::new(theme);
        fab.set_look(FAB);
        fab.set_radius(FAB_RADIUS);
        fab.set_size_request(BASE, BASE);
        fab.set_overflow(gtk4::Overflow::Hidden);
        let fab_icon = text::symbol("edit", FAB_ICON);
        text::set_color(&fab_icon, "colOnPrimaryContainer");
        let fab_text = text::styled_sized(&tr("Config file"), TAB_TEXT);
        text::set_color(&fab_text, "colOnPrimaryContainer");
        fab_text.set_margin_start(FAB_TEXT_GAP);
        let fab_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
        fab_row.set_halign(gtk4::Align::Start);
        fab_row.set_valign(gtk4::Align::Center);
        let icon_width = fab_icon.measure(gtk4::Orientation::Horizontal, -1).1;
        fab_icon.set_margin_start((BASE - icon_width) / 2);
        fab_row.append(&fab_icon);
        fab_row.append(&fab_text);
        fab.set_content(&fab_row, 0, 0);
        column.append(&fab);

        let search = TextField::new(theme, Style::Outlined, &tr("Search"));
        search.root.set_margin_start(FIELD_MARGIN);
        search.root.set_margin_end(FIELD_MARGIN);
        column.append(&search.root);

        let list = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        let scroller = gtk4::ScrolledWindow::new();
        scroller.set_policy(gtk4::PolicyType::Never, gtk4::PolicyType::Automatic);
        scroller.set_vexpand(true);
        scroller.set_child(Some(&list));
        crate::ui::widgets::input::flickable::follow_scroll_settings(&scroller);
        column.append(&scroller);

        let results = gtk4::Box::new(gtk4::Orientation::Vertical, segment::GAP);
        let results_scroller = gtk4::ScrolledWindow::new();
        results_scroller.set_policy(gtk4::PolicyType::Never, gtk4::PolicyType::Automatic);
        results_scroller.set_vexpand(true);
        results_scroller.set_child(Some(&results));
        results_scroller.set_visible(false);
        crate::ui::widgets::input::flickable::follow_scroll_settings(&results_scroller);
        column.append(&results_scroller);

        let tabs: Vec<Rc<Tab>> = (0..PAGES.len()).map(|page| Tab::new(theme, page)).collect();
        for tab in &tabs {
            list.append(&tab.segment.widget);
        }
        let widest = tabs.iter().map(|tab| tab.visual_width).max().unwrap_or(0);

        let root = FixedWidth::new(expanded_width(widest));
        root.set_child(&column);

        let fab_tip = Tooltip::new(&fab, theme, tooltip::Kind::Styled);
        fab_tip.set_text(&tr(
            "Open the shell config file\nAlternatively right-click to copy path",
        ));
        tooltip::hover_delay(&fab, &fab_tip, 0);

        let rail = Rc::new(Rail {
            root,
            theme: theme.clone(),
            is_expanded: Cell::new(true),
            has_user_choice: Cell::new(false),
            width: Cell::new(Tween::new(
                expanded_width(widest) as f64,
                WIDTH_MILLIS,
                EXPRESSIVE_EFFECTS,
            )),
            is_ticking: Cell::new(false),
            toggle_icon,
            toggle_icon_holder,
            fab: fab.clone(),
            fab_icon,
            fab_text,
            copy_notice_timer: RefCell::new(None),
            search: search.clone(),
            scroller,
            list,
            results_scroller,
            results,
            result_segments: RefCell::new(Vec::new()),
            hits: RefCell::new(Vec::new()),
            index: RefCell::new(None),
            tabs,
            current_page: Cell::new(0),
            should_reveal_current: Cell::new(false),
            on_selected: RefCell::new(None),
            on_found: RefCell::new(None),
            _tips: vec![fab_tip],
        });

        toggle_button.connect_down({
            let rail = Rc::downgrade(&rail);
            move || {
                if let Some(rail) = rail.upgrade() {
                    rail.has_user_choice.set(true);
                    rail.set_expanded(!rail.is_expanded.get());
                }
            }
        });
        fab.connect_down(|| {
            process::launch(&["xdg-open", &config::config_path().to_string_lossy()]);
        });
        fab.connect_alt({
            let rail = Rc::downgrade(&rail);
            move |_| {
                if let Some(rail) = rail.upgrade() {
                    rail.copy_path();
                }
            }
        });
        search.connect_changed({
            let rail = Rc::downgrade(&rail);
            move || {
                if let Some(rail) = rail.upgrade() {
                    rail.filter(&rail.search.text());
                }
            }
        });
        search.connect_accepted({
            let rail = Rc::downgrade(&rail);
            move || {
                let Some(rail) = rail.upgrade() else {
                    return;
                };
                let first_hit = rail.hits.borrow().first().cloned();
                if let Some(hit) = first_hit {
                    rail.choose(&hit);
                }
            }
        });
        for tab in &rail.tabs {
            let press_gesture = gtk4::GestureClick::new();
            press_gesture.connect_pressed({
                let rail = Rc::downgrade(&rail);
                let page = tab.page;
                move |_, _, _, _| {
                    let Some(rail) = rail.upgrade() else {
                        return;
                    };
                    let on_selected = rail.on_selected.borrow().clone();
                    if let Some(on_selected) = on_selected {
                        on_selected(page);
                    }
                }
            });
            tab.segment.widget.add_controller(press_gesture);
        }
        rail.scroller.vadjustment().connect_changed({
            let rail = Rc::downgrade(&rail);
            move |_| {
                let rail = rail.clone();
                glib::idle_add_local_once(move || {
                    if let Some(rail) = rail.upgrade() {
                        rail.reveal_current();
                    }
                });
            }
        });
        rail.set_current_page(0);
        rail
    }

    pub fn connect_selected(&self, action: impl Fn(usize) + 'static) {
        self.on_selected.replace(Some(Rc::new(action)));
    }

    pub fn connect_found(&self, action: impl Fn(&Hit) + 'static) {
        self.on_found.replace(Some(Rc::new(action)));
    }

    fn choose(&self, hit: &Hit) {
        let on_found = self.on_found.borrow().clone();
        if let Some(on_found) = on_found {
            on_found(hit);
        }
    }

    pub fn current_page(&self) -> usize {
        self.current_page.get()
    }

    pub fn set_current_page(&self, page: usize) {
        self.current_page.set(page);
        for tab in &self.tabs {
            tab.set_selected(tab.page == page);
        }
        self.should_reveal_current.set(true);
        self.reveal_current();
    }

    pub fn type_into_search(self: &Rc<Self>, key_controller: &gtk4::EventControllerKey) -> bool {
        self.set_expanded(true);
        self.search.type_from(key_controller)
    }

    pub fn follow_window_width(self: &Rc<Self>, width: i32) {
        if self.has_user_choice.get() {
            return;
        }
        self.set_expanded(width > EXPAND_ABOVE_WIDTH);
    }

    fn set_expanded(self: &Rc<Self>, is_expanded: bool) {
        if self.is_expanded.replace(is_expanded) == is_expanded {
            return;
        }
        self.toggle_icon
            .set_text(if is_expanded { "menu_open" } else { "menu" });
        self.toggle_icon_holder
            .rotate_to(if is_expanded { 0.0 } else { -180.0 });
        self.search.root.set_visible(is_expanded);
        self.fab_text.set_visible(is_expanded);
        if !is_expanded {
            self.search.set_text("");
        }
        self.fab.set_halign(if is_expanded {
            gtk4::Align::Fill
        } else {
            gtk4::Align::Start
        });
        for tab in &self.tabs {
            tab.set_expanded(is_expanded);
        }
        let widest = self
            .tabs
            .iter()
            .map(|tab| tab.visual_width)
            .max()
            .unwrap_or(0);
        let target = if is_expanded {
            expanded_width(widest)
        } else {
            BASE
        };
        self.animate_width(target);
    }

    fn animate_width(self: &Rc<Self>, target: i32) {
        let root = &self.root;
        let now = root
            .frame_clock()
            .map(|clock| clock.frame_time())
            .unwrap_or_else(glib::monotonic_time);
        let mut tween = self.width.get();
        if !root.is_mapped() {
            tween.jump(target as f64);
            self.width.set(tween);
            root.set_width(target);
            return;
        }
        tween.retarget(target as f64, now);
        self.width.set(tween);
        if self.is_ticking.replace(true) {
            return;
        }
        let rail = Rc::downgrade(self);
        root.add_tick_callback(move |root, clock| {
            let Some(rail) = rail.upgrade() else {
                return glib::ControlFlow::Break;
            };
            let tween = rail.width.get();
            let now = clock.frame_time();
            root.set_width(tween.value(now).round() as i32);
            if tween.is_running(now) {
                return glib::ControlFlow::Continue;
            }
            rail.is_ticking.set(false);
            glib::ControlFlow::Break
        });
    }

    fn filter(self: &Rc<Self>, query: &str) {
        let is_searching = !query.trim().is_empty();
        self.scroller.set_visible(!is_searching);
        self.results_scroller.set_visible(is_searching);
        while let Some(child) = self.results.first_child() {
            self.results.remove(&child);
        }
        self.result_segments.borrow_mut().clear();
        let hits = if is_searching {
            self.index
                .borrow_mut()
                .get_or_insert_with(Index::new)
                .search(query)
        } else {
            Vec::new()
        };
        if is_searching && hits.is_empty() {
            let empty_label = text::styled_sized(&tr("No settings found"), TAB_TEXT);
            text::set_color(&empty_label, "colSubtext");
            empty_label.set_margin_top(RESULT_PADDING);
            self.results.append(&empty_label);
        }
        let count = hits.len().min(RESULT_LIMIT);
        for (index, hit) in hits.iter().take(count).enumerate() {
            self.results
                .append(&self.result_row(hit, Position::from_index(index, count)));
        }
        self.results_scroller.vadjustment().set_value(0.0);
        self.hits.replace(hits);
    }

    fn result_row(self: &Rc<Self>, hit: &Hit, position: Position) -> gtk4::Overlay {
        let lines = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        lines.set_valign(gtk4::Align::Center);
        lines.set_margin_start(RESULT_PADDING);
        lines.set_margin_end(RESULT_PADDING);
        let title = text::styled_sized(&hit.title, TAB_TEXT);
        text::set_color(&title, "colOnLayer1");
        title.set_xalign(0.0);
        title.set_ellipsize(gtk4::pango::EllipsizeMode::End);
        lines.append(&Centered::filling_width(&title));
        if !hit.trail.is_empty() {
            let trail = text::styled_sized(&hit.trail, pixel_size::SMALLER);
            text::set_color(&trail, "colSubtext");
            trail.set_xalign(0.0);
            trail.set_ellipsize(gtk4::pango::EllipsizeMode::End);
            lines.append(&Centered::filling_width(&trail));
        }
        let segment = Segment::new(&self.theme, position, &lines);
        segment.widget.set_size_request(-1, RESULT_HEIGHT);
        let click = gtk4::GestureClick::new();
        click.set_button(gtk4::gdk::BUTTON_PRIMARY);
        click.connect_released({
            let rail = Rc::downgrade(self);
            let hit = hit.clone();
            move |gesture, _, x, y| {
                let is_inside = gesture.widget().is_some_and(|widget| widget.contains(x, y));
                if let (true, Some(rail)) = (is_inside, rail.upgrade()) {
                    rail.choose(&hit);
                }
            }
        });
        segment.widget.add_controller(click);
        segment.widget.set_focusable(true);
        let key_controller = gtk4::EventControllerKey::new();
        key_controller.connect_key_pressed({
            let rail = Rc::downgrade(self);
            let hit = hit.clone();
            move |_, key, _, _| {
                let is_activation = matches!(
                    key,
                    gtk4::gdk::Key::Return | gtk4::gdk::Key::KP_Enter | gtk4::gdk::Key::space
                );
                let Some(rail) = rail.upgrade().filter(|_| is_activation) else {
                    return glib::Propagation::Proceed;
                };
                rail.choose(&hit);
                glib::Propagation::Stop
            }
        });
        segment.widget.add_controller(key_controller);
        let widget = segment.widget.clone();
        self.result_segments.borrow_mut().push(segment);
        widget
    }

    fn copy_path(&self) {
        self.root
            .clipboard()
            .set_text(&config::config_path().to_string_lossy());
        self.fab_icon.set_text("check");
        self.fab_text.set_text(&tr("Path copied"));
        if let Some(timer) = self.copy_notice_timer.take() {
            timer.remove();
        }
        let icon = self.fab_icon.clone();
        let label = self.fab_text.clone();
        let timer = glib::timeout_add_local_once(COPY_NOTICE_DURATION, move || {
            icon.set_text("edit");
            label.set_text(&tr("Config file"));
        });
        self.copy_notice_timer.replace(Some(timer));
    }

    fn reveal_current(&self) {
        if !self.should_reveal_current.get() {
            return;
        }
        let tab = &self.tabs[self.current_page.get()];
        let adjustment = self.scroller.vadjustment();
        let Some(bounds) = tab.segment.widget.compute_bounds(&self.list) else {
            return;
        };
        if adjustment.page_size() <= 0.0 {
            return;
        }
        self.should_reveal_current.set(false);
        let top = bounds.y() as f64 - tab.segment.widget.margin_top() as f64;
        let bottom = (bounds.y() + bounds.height()) as f64;
        if top < adjustment.value() {
            adjustment.set_value(top);
        } else if bottom > adjustment.value() + adjustment.page_size() {
            adjustment.set_value(bottom - adjustment.page_size());
        }
    }
}

fn expanded_width(widest: i32) -> i32 {
    widest.max(MIN_WIDTH)
}

impl Tab {
    fn new(theme: &SharedTheme, page: usize) -> Rc<Self> {
        let info = &PAGES[page];
        let (group, position) = locate(page);

        let tint = Paint::new({
            let theme = theme.clone();
            move |snapshot, width, height| {
                let color = theme.borrow().colors.group_tint(group);
                let rect = graphene::Rect::new(0.0, 0.0, width, height);
                snapshot.push_rounded_clip(&gsk::RoundedRect::from_rect(rect, ICON_TILE_RADIUS));
                snapshot.append_color(&color, &rect);
                snapshot.pop();
            }
        });
        tint.set_size_request(ICON_TILE_SIZE, ICON_TILE_SIZE);
        let icon = text::symbol(info.icon, TAB_ICON);
        text::set_color(
            &icon,
            &format!("colOnGroupTint{}", group % GROUP_TINT_COUNT),
        );
        let icon_tile = gtk4::Overlay::new();
        icon_tile.set_child(Some(&tint));
        icon_tile.add_overlay(&Centered::integral(&icon));
        icon_tile.set_valign(gtk4::Align::Center);
        icon_tile.set_margin_start((BASE - ICON_TILE_SIZE) / 2);
        icon_tile.set_margin_end((BASE - ICON_TILE_SIZE) / 2);

        let name = tr(info.name);
        let label = text::styled_sized(&name, TAB_TEXT);
        label.add_css_class("color-fade");
        text::set_color(&label, "colOnLayer1");
        label.set_valign(gtk4::Align::Center);
        label.set_margin_start(LABEL_INSET);
        let visual_width =
            BASE + LABEL_INSET + label.measure(gtk4::Orientation::Horizontal, -1).1 + LABEL_GAP;
        let content = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
        content.set_halign(gtk4::Align::Start);
        content.append(&icon_tile);
        content.append(&label);

        let segment = Segment::new(theme, position, &content);
        segment.widget.set_size_request(-1, BASE);
        segment
            .widget
            .set_margin_top(match (page, info.starts_group) {
                (0, _) => 0,
                (_, true) => GROUP_SPACING,
                (_, false) => segment::GAP,
            });

        let tip = Tooltip::new(&segment.widget, theme, tooltip::Kind::Styled);
        tip.set_text(&name);

        let tab = Rc::new(Tab {
            page,
            segment: segment.clone(),
            icon,
            label,
            visual_width,
            last_fill: Cell::new(f64::NAN),
            is_expanded: Cell::new(true),
            tip,
        });

        let motion_controller = gtk4::EventControllerMotion::new();
        motion_controller.connect_enter({
            let tab = Rc::downgrade(&tab);
            move |_, _, _| {
                if let Some(tab) = tab.upgrade() {
                    tab.tip.show(!tab.is_expanded.get());
                }
            }
        });
        motion_controller.connect_leave({
            let tab = Rc::downgrade(&tab);
            move |_| {
                if let Some(tab) = tab.upgrade() {
                    tab.tip.show(false);
                }
            }
        });
        segment.widget.add_controller(motion_controller);
        segment.connect_fill({
            let tab = Rc::downgrade(&tab);
            move |fill| {
                if let Some(tab) = tab.upgrade() {
                    tab.paint_fill(fill);
                }
            }
        });
        tab
    }

    fn set_selected(&self, is_selected: bool) {
        self.segment.set_selected(is_selected);
        text::set_color(
            &self.label,
            if is_selected {
                "m3onSecondaryContainer"
            } else {
                "colOnLayer1"
            },
        );
    }

    fn set_expanded(&self, is_expanded: bool) {
        self.is_expanded.set(is_expanded);
        self.label.set_visible(is_expanded);
        if is_expanded {
            self.tip.show(false);
        }
    }

    fn paint_fill(&self, fill: f64) {
        let fill = (fill * 10.0).round() / 10.0;
        if self.last_fill.replace(fill) == fill {
            return;
        }
        text::set_symbol_font_weighted(&self.icon, TAB_ICON, fill, 400.0);
    }
}

fn locate(page: usize) -> (usize, Position) {
    let group = PAGES[..=page]
        .iter()
        .filter(|entry| entry.starts_group)
        .count();
    let start = PAGES[..=page]
        .iter()
        .rposition(|entry| entry.starts_group)
        .unwrap_or(0);
    let end = PAGES[page + 1..]
        .iter()
        .position(|entry| entry.starts_group)
        .map_or(PAGES.len(), |offset| page + 1 + offset);
    (group, Position::from_index(page - start, end - start))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pages_split_into_groups_with_ends_marked() {
        let mut groups: Vec<Vec<Position>> = Vec::new();
        for page in 0..PAGES.len() {
            let (group, position) = locate(page);
            if group == groups.len() {
                groups.push(Vec::new());
            }
            assert_eq!(group, groups.len() - 1);
            groups[group].push(position);
        }
        for group in &groups {
            assert_eq!(
                *group,
                (0..group.len())
                    .map(|index| Position::from_index(index, group.len()))
                    .collect::<Vec<_>>()
            );
        }
        assert_eq!(
            groups.len(),
            PAGES.iter().filter(|entry| entry.starts_group).count() + 1
        );
        assert!(groups.len() <= GROUP_TINT_COUNT);
    }
}
