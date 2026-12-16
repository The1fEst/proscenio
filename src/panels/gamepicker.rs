use gtk4::gdk;
use gtk4::gio;
use gtk4::glib;
use gtk4::graphene;
use gtk4::gsk;
use gtk4::pango;
use gtk4::prelude::*;
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use crate::panels::settings::Settings;
use crate::platform::hyprland::gamerules;
use crate::platform::hyprland::hypr;
use crate::platform::hyprland::windowfocus::reveal_window;
use crate::platform::system::appicon;
use crate::platform::wayland::capture::{Capture, MAX_FAILURES, choose_retry_delay};
use crate::platform::wayland::grab::Grab;
use crate::services::Services;
use crate::services::hyprland::gamemark;
use crate::services::hyprland::games::{Game, Games};
use crate::services::hyprland::hyprstate::HyprState;
use crate::services::session::states::States;
use crate::ui::theme::{SharedTheme, rounding};
use crate::ui::widgets::display::paint::Paint;
use crate::ui::widgets::display::text;
use crate::ui::widgets::input::ripple::{Look, RippleButton};
use crate::ui::widgets::overlay::windowdialog::{PADDING, Place, WindowDialog};

const NAMESPACE: &str = "proscenio:gamePicker";
const SETTINGS_PAGE: &str = "games";
const MAX_PREVIEW_WIDTH: f64 = 300.0;
const MIN_PREVIEW_WIDTH: f64 = 80.0;
const PREVIEW_ASPECT: f64 = 16.0 / 9.0;
const MAX_SCREEN_PART: f64 = 0.9;
const CARD_PADDING: i32 = 8;
const CARD_SPACING: i32 = 4;
const TITLE_SPACING: i32 = 8;
const TITLE_ICON_SIZE: i32 = 20;
const PLACEHOLDER_ICON_SIZE: i32 = 64;

#[derive(Debug, PartialEq)]
enum Action {
    Reveal(String),
    Hide(String),
    Pick,
    OpenSettings,
}

fn choose_action(
    games: &[Game],
    focused_monitor: &str,
    has_games_workspace: bool,
) -> Option<Action> {
    let focused_special_game = games.iter().find(|game| {
        game.is_focused_on(focused_monitor) && game.workspace.starts_with(hypr::SPECIAL_PREFIX)
    });
    if let Some(game) = focused_special_game {
        return Some(Action::Hide(game.workspace.clone()));
    }
    match games {
        [] => (!has_games_workspace).then_some(Action::OpenSettings),
        [game] => Some(Action::Reveal(game.address.clone())),
        _ => Some(Action::Pick),
    }
}

fn choose_first_index(games: &[Game], focused_monitor: &str) -> usize {
    games
        .iter()
        .position(|game| !game.is_focused_on(focused_monitor))
        .unwrap_or(0)
}

fn is_game_address(games: &[Game], event_address: &str) -> bool {
    games
        .iter()
        .any(|game| game.address.strip_prefix("0x") == Some(event_address))
}

fn order_games(shown_addresses: &[String], mut games: Vec<Game>) -> Vec<Game> {
    games.sort_by_key(|game| {
        shown_addresses
            .iter()
            .position(|address| *address == game.address)
            .unwrap_or(usize::MAX)
    });
    games
}

fn follow_selection(shown_addresses: &[String], index: usize, games: &[Game]) -> usize {
    let find_index = |address: &String| games.iter().position(|game| game.address == *address);
    shown_addresses
        .get(index)
        .and_then(find_index)
        .unwrap_or_else(|| {
            let remaining_count = shown_addresses
                .iter()
                .take(index)
                .filter(|address| find_index(address).is_some())
                .count();
            remaining_count.min(games.len().saturating_sub(1))
        })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Direction {
    Previous,
    Next,
}

fn find_direction(key: gdk::Key, is_shift_held: bool) -> Option<Direction> {
    match key {
        gdk::Key::Left | gdk::Key::KP_Left | gdk::Key::ISO_Left_Tab => Some(Direction::Previous),
        gdk::Key::Tab if is_shift_held => Some(Direction::Previous),
        gdk::Key::Right | gdk::Key::KP_Right | gdk::Key::Tab => Some(Direction::Next),
        _ => None,
    }
}

fn step_index(index: usize, count: usize, direction: Direction) -> usize {
    match direction {
        Direction::Previous => (index + count - 1) % count,
        Direction::Next => (index + 1) % count,
    }
}

fn compute_preview_width(screen_width: f64, card_count: usize) -> i32 {
    let count = card_count.max(1) as f64;
    let spacing = CARD_SPACING as f64 * (count - 1.0) + 2.0 * CARD_PADDING as f64 * count;
    let available_width = screen_width * MAX_SCREEN_PART - 2.0 * PADDING - spacing;
    (available_width / count)
        .clamp(MIN_PREVIEW_WIDTH, MAX_PREVIEW_WIDTH)
        .floor() as i32
}

fn compute_dialog_width(preview_width: i32, card_count: usize) -> f64 {
    let count = card_count.max(1) as i32;
    let row_width = (preview_width + 2 * CARD_PADDING) * count + CARD_SPACING * (count - 1);
    row_width as f64 + 2.0 * PADDING
}

fn fit_centered(size: (f32, f32), bounds: (f32, f32)) -> graphene::Rect {
    let scale = (bounds.0 / size.0).min(bounds.1 / size.1);
    let (width, height) = (size.0 * scale, size.1 * scale);
    graphene::Rect::new(
        (bounds.0 - width) / 2.0,
        (bounds.1 - height) / 2.0,
        width,
        height,
    )
}

struct Card {
    address: String,
    button: RippleButton,
    title_label: gtk4::Label,
    picture: Paint,
    texture: Rc<RefCell<Option<gdk::Texture>>>,
    failure_count: Cell<u32>,
    is_alive: Cell<bool>,
}

impl Card {
    fn set_selected(&self, is_selected: bool) {
        self.button.set_toggled(is_selected);
        text::set_color(
            &self.title_label,
            if is_selected {
                "colOnSecondaryContainer"
            } else {
                "colOnSurface"
            },
        );
    }
}

struct View {
    picker: Weak<GamePicker>,
    theme: SharedTheme,
    monitor: gdk::Monitor,
    window: gtk4::ApplicationWindow,
    dialog: Rc<WindowDialog>,
    grab: Option<Rc<Grab>>,
    capture: Option<Rc<Capture>>,
    row: gtk4::Box,
    cards: RefCell<Vec<Rc<Card>>>,
    selected_index: Cell<usize>,
}

pub struct GamePicker {
    app: gtk4::Application,
    theme: SharedTheme,
    games: Games,
    hypr: HyprState,
    states: States,
    settings_window: Rc<Settings>,
    open_view: RefCell<Option<Rc<View>>>,
    closing_view: RefCell<Option<Rc<View>>>,
}

impl GamePicker {
    pub fn new(
        app: &gtk4::Application,
        theme: &SharedTheme,
        services: &Services,
        settings_window: &Rc<Settings>,
    ) -> Rc<Self> {
        let picker = Rc::new(GamePicker {
            app: app.clone(),
            theme: theme.clone(),
            games: services.games.clone(),
            hypr: services.hypr.clone(),
            states: services.states.clone(),
            settings_window: settings_window.clone(),
            open_view: RefCell::new(None),
            closing_view: RefCell::new(None),
        });
        services
            .games
            .subscribe({
                let picker = Rc::downgrade(&picker);
                move || {
                    if let Some(picker) = picker.upgrade() {
                        picker.refresh();
                    }
                }
            })
            .detach();
        services
            .events
            .subscribe({
                let picker = Rc::downgrade(&picker);
                move |event, data| {
                    if event == "windowtitle"
                        && let Some(picker) = picker.upgrade()
                        && picker.open_view.borrow().is_some()
                        && is_game_address(&picker.games.list(), data)
                    {
                        picker.hypr.refresh();
                    }
                }
            })
            .detach();
        services
            .states
            .subscribe({
                let picker = Rc::downgrade(&picker);
                move || {
                    if let Some(picker) = picker.upgrade()
                        && picker.states.is_screen_locked.get()
                    {
                        picker.close();
                    }
                }
            })
            .detach();
        if let Some(display) = gdk::Display::default() {
            display.monitors().connect_items_changed({
                let picker = Rc::downgrade(&picker);
                move |monitors, _, _, _| {
                    if let Some(picker) = picker.upgrade() {
                        picker.close_on_lost_monitor(monitors);
                    }
                }
            });
        }
        picker
    }

    pub fn toggle(self: &Rc<Self>) {
        if self.open_view.borrow().is_some() {
            self.dismiss();
            return;
        }
        if self.states.is_screen_locked.get() {
            return;
        }
        let games = self.games.fetch();
        let focused_monitor = hypr::focused_monitor().unwrap_or_default();
        let game_settings = gamerules::read();
        let has_games_workspace = game_settings.is_enabled && game_settings.has_own_workspace;
        match choose_action(&games, &focused_monitor, has_games_workspace) {
            Some(Action::Reveal(address)) => reveal_window(&address),
            Some(Action::Hide(workspace)) => hypr::toggle_special_workspace(&workspace),
            Some(Action::Pick) => self.open(games, &focused_monitor),
            Some(Action::OpenSettings) => self.settings_window.open(Some(SETTINGS_PAGE)),
            None => {}
        }
    }

    pub fn toggle_mark(&self) {
        if self.states.is_screen_locked.get() {
            return;
        }
        gamemark::toggle(|| self.settings_window.open(Some(SETTINGS_PAGE)));
    }

    fn open(self: &Rc<Self>, games: Vec<Game>, focused_monitor: &str) {
        self.close();
        let Some(display) = gdk::Display::default() else {
            return;
        };
        let monitors: Vec<gdk::Monitor> = display
            .monitors()
            .iter::<gdk::Monitor>()
            .flatten()
            .collect();
        let Some(monitor) = monitors
            .iter()
            .find(|monitor| monitor.connector().as_deref() == Some(focused_monitor))
            .or(monitors.first())
        else {
            return;
        };
        let selected_index = choose_first_index(&games, focused_monitor);
        let view = View::new(self, monitor);
        view.show_games(games);
        view.select(selected_index);
        self.open_view.replace(Some(view.clone()));
        view.window.present();
        view.dialog.show(true, || {});
        if let (Some(grab), Some(surface)) = (view.grab.as_ref(), view.window.surface()) {
            let picker = Rc::downgrade(self);
            grab.hold_after_frame(&surface, move || {
                if let Some(picker) = picker.upgrade() {
                    picker.dismiss();
                }
            });
        }
    }

    fn refresh(self: &Rc<Self>) {
        let Some(view) = self.open_view.borrow().clone() else {
            return;
        };
        let games = self.games.list();
        if games.is_empty() {
            self.dismiss();
        } else {
            view.show_games(games);
        }
    }

    fn choose(self: &Rc<Self>, address: &str) {
        if self.open_view.borrow().is_none() {
            return;
        }
        self.close();
        if let Some(display) = gdk::Display::default() {
            display.sync();
        }
        reveal_window(address);
    }

    fn dismiss(self: &Rc<Self>) {
        let Some(view) = self.open_view.take() else {
            return;
        };
        view.stop();
        view.window.set_keyboard_mode(KeyboardMode::None);
        let dialog = view.dialog.clone();
        self.closing_view.replace(Some(view));
        let picker = Rc::downgrade(self);
        dialog.show(false, move || {
            if let Some(picker) = picker.upgrade() {
                picker.close();
            }
        });
    }

    fn close(&self) {
        for view in [self.open_view.take(), self.closing_view.take()]
            .into_iter()
            .flatten()
        {
            view.stop();
            view.window.destroy();
        }
    }

    fn close_on_lost_monitor(&self, monitors: &gio::ListModel) {
        let has_lost_monitor = [&self.open_view, &self.closing_view].iter().any(|view| {
            view.borrow().as_ref().is_some_and(|view| {
                !monitors
                    .iter::<gdk::Monitor>()
                    .flatten()
                    .any(|monitor| monitor == view.monitor)
            })
        });
        if has_lost_monitor {
            self.close();
        }
    }
}

impl View {
    fn new(picker: &Rc<GamePicker>, monitor: &gdk::Monitor) -> Rc<Self> {
        let dialog = WindowDialog::new(&picker.theme, None);
        dialog.set_scrim_radius(0.0);
        dialog.connect_dismiss({
            let picker = Rc::downgrade(picker);
            move || {
                if let Some(picker) = picker.upgrade() {
                    picker.dismiss();
                }
            }
        });
        let row = gtk4::Box::new(gtk4::Orientation::Horizontal, CARD_SPACING);
        dialog.column.add(&row, Place::wide());

        let window = gtk4::ApplicationWindow::builder()
            .application(&picker.app)
            .child(&dialog.root)
            .build();
        window.init_layer_shell();
        window.set_namespace(Some(NAMESPACE));
        window.set_monitor(Some(monitor));
        window.set_layer(Layer::Overlay);
        for edge in [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right] {
            window.set_anchor(edge, true);
        }
        window.set_exclusive_zone(-1);
        window.set_keyboard_mode(KeyboardMode::OnDemand);

        let view = Rc::new(View {
            picker: Rc::downgrade(picker),
            theme: picker.theme.clone(),
            monitor: monitor.clone(),
            grab: Grab::new(&WidgetExt::display(&window)),
            capture: Capture::new(&window),
            window,
            dialog,
            row,
            cards: RefCell::new(Vec::new()),
            selected_index: Cell::new(0),
        });

        let key_controller = gtk4::EventControllerKey::new();
        key_controller.set_propagation_phase(gtk4::PropagationPhase::Capture);
        key_controller.connect_key_pressed({
            let view = Rc::downgrade(&view);
            move |_, key, _, modifiers| {
                let is_handled = view.upgrade().is_some_and(|view| {
                    view.handle_key(key, modifiers.contains(gdk::ModifierType::SHIFT_MASK))
                });
                if is_handled {
                    glib::Propagation::Stop
                } else {
                    glib::Propagation::Proceed
                }
            }
        });
        view.window.add_controller(key_controller);
        view
    }

    fn handle_key(&self, key: gdk::Key, is_shift_held: bool) -> bool {
        let count = self.cards.borrow().len();
        if count == 0 {
            return false;
        }
        if let Some(direction) = find_direction(key, is_shift_held) {
            self.select(step_index(self.selected_index.get(), count, direction));
            return true;
        }
        if !matches!(key, gdk::Key::Return | gdk::Key::KP_Enter) {
            return false;
        }
        let address = self
            .cards
            .borrow()
            .get(self.selected_index.get())
            .map(|card| card.address.clone());
        if let (Some(picker), Some(address)) = (self.picker.upgrade(), address) {
            picker.choose(&address);
        }
        true
    }

    fn select(&self, index: usize) {
        self.selected_index.set(index);
        for (position, card) in self.cards.borrow().iter().enumerate() {
            card.set_selected(position == index);
        }
    }

    fn show_games(&self, games: Vec<Game>) {
        let shown_addresses: Vec<String> = self
            .cards
            .borrow()
            .iter()
            .map(|card| card.address.clone())
            .collect();
        let games = order_games(&shown_addresses, games);
        let selected_index = follow_selection(&shown_addresses, self.selected_index.get(), &games);
        let mut old_cards = self.cards.take();
        let cards = games
            .iter()
            .map(|game| {
                let position = old_cards
                    .iter()
                    .position(|card| card.address == game.address);
                match position {
                    Some(position) => {
                        let card = old_cards.remove(position);
                        card.title_label.set_text(&game.title);
                        card
                    }
                    None => self.add_card(game),
                }
            })
            .collect();
        for card in old_cards {
            card.is_alive.set(false);
            self.row.remove(&card.button);
        }
        self.cards.replace(cards);
        self.resize();
        self.select(selected_index);
    }

    fn resize(&self) {
        let cards = self.cards.borrow();
        let width = compute_preview_width(self.monitor.geometry().width() as f64, cards.len());
        let height = (width as f64 / PREVIEW_ASPECT).round() as i32;
        for card in cards.iter() {
            card.picture.set_size_request(width, height);
        }
        self.dialog
            .set_background_width(compute_dialog_width(width, cards.len()));
    }

    fn add_card(&self, game: &Game) -> Rc<Card> {
        let icons = gtk4::IconTheme::for_display(&WidgetExt::display(&self.window));
        let icon_name = appicon::guess(&icons, &game.class);
        let scale = self.monitor.scale_factor();
        let load_icon =
            |size: i32| appicon::load_icon(&icons, &icon_name, "image-missing", size, scale);

        let texture: Rc<RefCell<Option<gdk::Texture>>> = Rc::default();
        let picture = Paint::new({
            let texture = texture.clone();
            let placeholder = load_icon(PLACEHOLDER_ICON_SIZE);
            move |snapshot, width, height| match texture.borrow().as_ref() {
                Some(texture) => {
                    let bounds = fit_centered(
                        (texture.width() as f32, texture.height() as f32),
                        (width, height),
                    );
                    snapshot.push_rounded_clip(&gsk::RoundedRect::from_rect(
                        bounds,
                        rounding::SMALL as f32,
                    ));
                    snapshot.append_scaled_texture(texture, gsk::ScalingFilter::Trilinear, &bounds);
                    snapshot.pop();
                }
                None => {
                    let size = (PLACEHOLDER_ICON_SIZE as f32).min(height);
                    snapshot.save();
                    snapshot.translate(&graphene::Point::new(
                        (width - size) / 2.0,
                        (height - size) / 2.0,
                    ));
                    placeholder.snapshot(snapshot, size as f64, size as f64);
                    snapshot.restore();
                }
            }
        });

        let icon = gtk4::Image::from_paintable(Some(&load_icon(TITLE_ICON_SIZE)));
        icon.set_pixel_size(TITLE_ICON_SIZE);
        let title_label = text::styled(&game.title);
        title_label.set_ellipsize(pango::EllipsizeMode::End);
        title_label.set_hexpand(true);
        title_label.set_xalign(0.0);
        title_label.set_width_chars(0);
        title_label.set_max_width_chars(0);
        let title_row = gtk4::Box::new(gtk4::Orientation::Horizontal, TITLE_SPACING);
        title_row.append(&icon);
        title_row.append(&title_label);

        let column = gtk4::Box::new(gtk4::Orientation::Vertical, CARD_PADDING);
        column.append(&picture);
        column.append(&title_row);

        let button = RippleButton::new(&self.theme);
        button.set_radius(rounding::SMALL as f64 + CARD_PADDING as f64);
        button.set_look(Look {
            toggled: |theme| theme.colors.col_secondary_container,
            toggled_hover: |theme| theme.colors.col_secondary_container_hover,
            ripple_toggled: |theme| theme.colors.col_secondary_container_active,
            ..Look::default()
        });
        button.set_content(&column, CARD_PADDING, CARD_PADDING);
        button.set_focusable(false);
        button.connect_clicked({
            let picker = self.picker.clone();
            let address = game.address.clone();
            move |_| {
                if let Some(picker) = picker.upgrade() {
                    picker.choose(&address);
                }
            }
        });
        self.row.append(&button);

        let card = Rc::new(Card {
            address: game.address.clone(),
            button,
            title_label,
            picture,
            texture,
            failure_count: Cell::new(0),
            is_alive: Cell::new(true),
        });
        if let Some(capture) = &self.capture {
            let limit = (
                MAX_PREVIEW_WIDTH as u32 * scale as u32,
                (MAX_PREVIEW_WIDTH / PREVIEW_ASPECT * scale as f64).ceil() as u32,
            );
            request_frame(capture.clone(), card.clone(), limit);
        }
        card
    }

    fn stop(&self) {
        if let Some(grab) = &self.grab {
            grab.release();
        }
        for card in self.cards.borrow().iter() {
            card.is_alive.set(false);
        }
        if let Some(capture) = &self.capture {
            capture.stop();
        }
    }
}

fn request_frame(capture: Rc<Capture>, card: Rc<Card>, limit: (u32, u32)) {
    let is_first_frame = card.texture.borrow().is_none();
    let address = card.address.clone();
    let title = card.title_label.text();
    let next_capture = capture.clone();
    let on_frame = move |texture: Option<gdk::Texture>| {
        if !card.is_alive.get() {
            return;
        }
        match texture {
            Some(texture) => {
                card.failure_count.set(0);
                card.texture.replace(Some(texture));
                card.picture.queue_draw();
            }
            None => card.failure_count.set(card.failure_count.get() + 1),
        }
        let failure_count = card.failure_count.get();
        if failure_count >= MAX_FAILURES && card.texture.take().is_some() {
            card.picture.queue_draw();
        }
        let card = Rc::downgrade(&card);
        glib::timeout_add_local_once(choose_retry_delay(failure_count), move || {
            if let Some(card) = card.upgrade()
                && card.is_alive.get()
            {
                request_frame(next_capture, card, limit);
            }
        });
    };
    if is_first_frame {
        capture.grab(&address, &title, limit, on_frame);
    } else {
        capture.next_frame(&address, &title, limit, on_frame);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::panels::settings::pages;

    const GAMES_WORKSPACE: &str = "special:proscenio-games";

    fn build_game(address: &str, workspace: &str, monitor: Option<&str>) -> Game {
        Game {
            address: address.to_owned(),
            workspace: workspace.to_owned(),
            visible_monitor: monitor.map(str::to_owned),
            ..Game::default()
        }
    }

    fn build_focused_game(address: &str, workspace: &str, monitor: Option<&str>) -> Game {
        Game {
            is_last_focused: true,
            ..build_game(address, workspace, monitor)
        }
    }

    fn list_addresses(games: &[Game]) -> Vec<&str> {
        games.iter().map(|game| game.address.as_str()).collect()
    }

    #[test]
    fn one_game_is_revealed_unless_it_has_the_focus_on_a_special_workspace() {
        let reveal = || Some(Action::Reveal("0x1".to_owned()));
        for (game, action) in [
            (build_game("0x1", GAMES_WORKSPACE, None), reveal()),
            (build_game("0x1", GAMES_WORKSPACE, Some("DP-1")), reveal()),
            (
                build_focused_game("0x1", GAMES_WORKSPACE, Some("DP-1")),
                Some(Action::Hide(GAMES_WORKSPACE.to_owned())),
            ),
            (
                build_focused_game("0x1", GAMES_WORKSPACE, Some("DP-2")),
                reveal(),
            ),
            (build_focused_game("0x1", GAMES_WORKSPACE, None), reveal()),
            (build_focused_game("0x1", "3", Some("DP-1")), reveal()),
        ] {
            for has_games_workspace in [true, false] {
                assert_eq!(
                    choose_action(std::slice::from_ref(&game), "DP-1", has_games_workspace),
                    action,
                    "{game:?} {has_games_workspace}"
                );
            }
        }
    }

    #[test]
    fn several_games_open_the_picker_unless_one_has_the_focus_on_a_special_workspace() {
        let other_game = build_game("0x2", "3", Some("DP-1"));
        for (game, action) in [
            (
                build_focused_game("0x1", GAMES_WORKSPACE, Some("DP-1")),
                Some(Action::Hide(GAMES_WORKSPACE.to_owned())),
            ),
            (
                build_focused_game("0x1", GAMES_WORKSPACE, Some("DP-2")),
                Some(Action::Pick),
            ),
            (
                build_focused_game("0x1", GAMES_WORKSPACE, None),
                Some(Action::Pick),
            ),
            (
                build_focused_game("0x1", "2", Some("DP-1")),
                Some(Action::Pick),
            ),
            (
                build_game("0x1", GAMES_WORKSPACE, Some("DP-1")),
                Some(Action::Pick),
            ),
        ] {
            let mut games = [game, other_game.clone()];
            assert_eq!(choose_action(&games, "DP-1", true), action, "{games:?}");
            games.reverse();
            assert_eq!(choose_action(&games, "DP-1", true), action, "{games:?}");
        }
    }

    #[test]
    fn no_game_opens_the_settings_only_without_a_games_workspace() {
        assert!(pages::subpage(SETTINGS_PAGE).is_some());
        assert_eq!(choose_action(&[], "DP-1", true), None);
        assert_eq!(
            choose_action(&[], "DP-1", false),
            Some(Action::OpenSettings)
        );
    }

    #[test]
    fn the_latest_game_without_the_focus_is_selected_first() {
        let game = build_game("0x2", "3", Some("DP-1"));
        let focused_game = build_focused_game("0x1", "3", Some("DP-1"));
        let hidden_game = build_focused_game("0x1", GAMES_WORKSPACE, None);
        assert_eq!(
            choose_first_index(&[focused_game.clone(), game.clone()], "DP-1"),
            1
        );
        assert_eq!(
            choose_first_index(&[focused_game.clone(), game.clone()], "DP-2"),
            0
        );
        assert_eq!(choose_first_index(&[hidden_game, game], "DP-1"), 0);
        assert_eq!(choose_first_index(&[focused_game], "DP-1"), 0);
    }

    #[test]
    fn a_title_event_names_a_game_by_its_address_without_the_prefix() {
        let games = [build_game("0x55d0", "3", None)];
        assert!(is_game_address(&games, "55d0"));
        assert!(!is_game_address(&games, "55d1"));
    }

    #[test]
    fn arrows_and_tab_walk_the_cards_and_wrap_around() {
        for (key, is_shift_held, direction) in [
            (gdk::Key::Left, false, Some(Direction::Previous)),
            (gdk::Key::Right, false, Some(Direction::Next)),
            (gdk::Key::Tab, false, Some(Direction::Next)),
            (gdk::Key::Tab, true, Some(Direction::Previous)),
            (gdk::Key::ISO_Left_Tab, true, Some(Direction::Previous)),
            (gdk::Key::Return, false, None),
            (gdk::Key::Escape, false, None),
        ] {
            assert_eq!(find_direction(key, is_shift_held), direction, "{key:?}");
        }
        assert_eq!(step_index(0, 3, Direction::Next), 1);
        assert_eq!(step_index(2, 3, Direction::Next), 0);
        assert_eq!(step_index(0, 3, Direction::Previous), 2);
        assert_eq!(step_index(0, 1, Direction::Previous), 0);
    }

    #[test]
    fn cards_keep_their_order_and_the_selection_as_games_open_and_close() {
        let shown_addresses = ["0x1", "0x2", "0x3"].map(str::to_owned);
        let build_games = |addresses: &[&str]| {
            addresses
                .iter()
                .map(|address| build_game(address, "3", None))
                .collect::<Vec<_>>()
        };
        for (addresses, index, ordered_addresses, next_index) in [
            (&["0x3", "0x1", "0x2"][..], 1, &["0x1", "0x2", "0x3"][..], 1),
            (
                &["0x4", "0x2", "0x1", "0x3"],
                2,
                &["0x1", "0x2", "0x3", "0x4"],
                2,
            ),
            (&["0x3", "0x2"], 2, &["0x2", "0x3"], 1),
            (&["0x1", "0x3"], 1, &["0x1", "0x3"], 1),
            (&["0x3", "0x4"], 1, &["0x3", "0x4"], 0),
            (&["0x1", "0x2"], 2, &["0x1", "0x2"], 1),
        ] {
            let games = order_games(&shown_addresses, build_games(addresses));
            assert_eq!(list_addresses(&games), ordered_addresses);
            assert_eq!(
                follow_selection(&shown_addresses, index, &games),
                next_index,
                "{addresses:?} from {index}"
            );
        }
    }

    #[test]
    fn cards_shrink_until_the_dialog_fits_the_screen() {
        assert_eq!(compute_preview_width(1920.0, 2), 300);
        for (screen_width, card_count) in [(1920.0, 2), (1920.0, 8), (1080.0, 4)] {
            let preview_width = compute_preview_width(screen_width, card_count);
            assert!(compute_dialog_width(preview_width, card_count) <= screen_width * 0.9);
        }
        assert_eq!(compute_preview_width(1280.0, 40), 80);
    }

    #[test]
    fn a_frame_is_fitted_into_the_middle_of_its_card() {
        assert_eq!(
            fit_centered((800.0, 600.0), (400.0, 150.0)),
            graphene::Rect::new(100.0, 0.0, 200.0, 150.0)
        );
        assert_eq!(
            fit_centered((200.0, 50.0), (400.0, 180.0)),
            graphene::Rect::new(0.0, 40.0, 400.0, 100.0)
        );
    }
}
