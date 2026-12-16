mod fallback;
mod login;
mod runtime;

use gtk4::gdk;
use gtk4::gio;
use gtk4::glib;
use gtk4::prelude::*;
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use super::surfaces::{Surface, SurfaceCallbacks, SurfaceSources};
use super::wallpaper::LockWallpaper;
use super::{Context, Target};
use crate::core::config::{self, Config};
use crate::core::process;
use crate::panels::background::{self, Backdrop};
use crate::platform::dbus::sleep;
use crate::platform::greeter::greetd::{Connection, Request, SOCKET_VARIABLE, Secret};
use crate::platform::greeter::lastuser;
use crate::platform::greeter::passwd::{self, Account};
use crate::platform::greeter::sessions::WaylandSession;
use crate::platform::hyprland::hypr::Events;
use crate::services::hardware::battery::Battery;
use crate::services::hardware::xkb::Xkb;
use crate::services::session;
use crate::ui::theme::{SharedTheme, Theme};
use crate::ui::widgets::display::text;
use fallback::{DefaultWallpaper, TextureKey};
use login::{Action, Conversation};
use runtime::UserAppearance;

pub const COMMAND: &str = "greeter";
const APP_ID: &str = "dev.fEst.Proscenio.Greeter";
const NAMESPACE: &str = "proscenio:greeter";
const FIRST_FRAME_TIMEOUT: Duration = Duration::from_secs(10);
const REBUILD_DELAY: Duration = Duration::from_millis(100);
const WALLPAPER_WAIT: Duration = Duration::from_millis(300);
const RETIRE_DELAY: Duration = Duration::from_millis(200);

fn read_monitor_size(monitor: &gdk::Monitor) -> (f64, f64) {
    let area = monitor.geometry();
    (area.width() as f64, area.height() as f64)
}

pub fn run() -> glib::ExitCode {
    if std::env::var_os(SOCKET_VARIABLE).is_none() {
        eprintln!("greeter: {SOCKET_VARIABLE} is not set, greetd has to start this command");
        return glib::ExitCode::FAILURE;
    }
    let accounts = passwd::read_login_accounts();
    if accounts.is_empty() {
        eprintln!("greeter: no account can log in");
        return glib::ExitCode::FAILURE;
    }
    write_log_to_stderr();
    if let Err(error) = runtime::isolate_settings() {
        eprintln!("greeter: no place for the settings: {error}");
        return glib::ExitCode::FAILURE;
    }
    let account_index = lastuser::find_index(&accounts);
    let appearance = UserAppearance::read(&accounts[account_index]);
    if let Err(error) = appearance.apply() {
        eprintln!("greeter: the appearance is incomplete: {error}");
    }
    config::choose_renderer();
    text::disable_symbol_hinting();
    gtk4::disable_portals();
    let app = gtk4::Application::builder()
        .application_id(APP_ID)
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    let initial_state = Cell::new(Some((accounts, appearance)));
    app.connect_activate(move |app| {
        if let Some((accounts, appearance)) = initial_state.take() {
            std::mem::forget(app.hold());
            std::mem::forget(LoginScreen::open(app, accounts, account_index, appearance));
        }
    });
    app.run_with_args::<&str>(&[]);
    abort("the application ended");
}

// GLib's own writer sends records to the journal past stderr, without the identifier of `systemd-cat`.
fn write_log_to_stderr() {
    glib::log_set_writer_func(|level, fields| match level {
        glib::LogLevel::Info | glib::LogLevel::Debug => glib::LogWriterOutput::Handled,
        _ => glib::log_writer_standard_streams(level, fields),
    });
}

fn abort(reason: &str) -> ! {
    eprintln!("greeter: {reason}");
    process::exit_immediately(1)
}

struct LoginScreen {
    app: gtk4::Application,
    theme: SharedTheme,
    provider: gtk4::CssProvider,
    context: Rc<Context>,
    wallpaper: Rc<LockWallpaper>,
    battery: Battery,
    xkb: Xkb,
    accounts: Vec<Account>,
    account_index: Cell<usize>,
    appearance: RefCell<UserAppearance>,
    default_wallpaper: Rc<DefaultWallpaper>,
    surfaces: RefCell<Vec<Rc<Surface>>>,
    has_drawn: Cell<bool>,
    first_frame_timer: RefCell<Option<glib::SourceId>>,
    rebuild_timer: RefCell<Option<glib::SourceId>>,
    rebuild_task: RefCell<Option<glib::JoinHandle<()>>>,
    connection: RefCell<Option<Connection>>,
    conversation: RefCell<Option<Conversation>>,
}

impl LoginScreen {
    fn open(
        app: &gtk4::Application,
        accounts: Vec<Account>,
        account_index: usize,
        appearance: UserAppearance,
    ) -> Rc<Self> {
        if !gtk4_layer_shell::is_supported() {
            abort("the compositor has no layer shell");
        }
        let Some(display) = gdk::Display::default() else {
            abort("there is no Wayland display");
        };
        let connection = match Connection::open() {
            Ok(connection) => connection,
            Err(error) => abort(&format!("no connection to greetd: {error}")),
        };
        let provider = gtk4::CssProvider::new();
        gtk4::style_context_add_provider_for_display(
            &display,
            &provider,
            gtk4::STYLE_PROVIDER_PRIORITY_USER + 1,
        );
        let events = Events::default();
        let system_bus = gio::bus_get_sync(gio::BusType::System, gio::Cancellable::NONE).ok();
        let screen = Rc::new(LoginScreen {
            app: app.clone(),
            theme: Rc::new(RefCell::new(Theme::load(&Config::load()))),
            provider,
            context: Rc::new(Context::default()),
            wallpaper: LockWallpaper::new(None),
            battery: Battery::without_alerts(system_bus.clone()),
            xkb: Xkb::new(&events),
            accounts,
            account_index: Cell::new(account_index),
            appearance: RefCell::new(appearance),
            default_wallpaper: Rc::default(),
            surfaces: RefCell::new(Vec::new()),
            has_drawn: Cell::new(false),
            first_frame_timer: RefCell::new(None),
            rebuild_timer: RefCell::new(None),
            rebuild_task: RefCell::new(None),
            connection: RefCell::new(Some(connection)),
            conversation: RefCell::new(None),
        });
        events
            .subscribe({
                let xkb = screen.xkb.clone();
                move |event, _| {
                    if event == "configreloaded" {
                        xkb.fetch_layouts();
                    }
                }
            })
            .detach();
        events.start();
        if let Some(system_bus) = &system_bus {
            let subscription = sleep::subscribe_to_resume(system_bus, {
                let screen = Rc::downgrade(&screen);
                move || {
                    if let Some(screen) = screen.upgrade() {
                        screen.queue_rebuild();
                    }
                }
            });
            std::mem::forget(subscription);
        }
        screen.watch_monitors(&display);
        screen.load_theme();
        screen.show_account();
        screen.rebuild();
        screen
    }

    fn account(&self) -> &Account {
        &self.accounts[self.account_index.get()]
    }

    fn load_theme(&self) {
        let config = Config::load();
        text::init(&config);
        let theme = Theme::load(&config);
        self.provider.load_from_string(&theme.css());
        self.theme.replace(theme);
    }

    fn watch_monitors(self: &Rc<Self>, display: &gdk::Display) {
        let queue_rebuild = {
            let screen = Rc::downgrade(self);
            move || {
                if let Some(screen) = screen.upgrade() {
                    screen.queue_rebuild();
                }
            }
        };
        let watch_geometry = {
            let queue_rebuild = queue_rebuild.clone();
            move |monitor: &gdk::Monitor| {
                let queue_rebuild = queue_rebuild.clone();
                monitor.connect_geometry_notify(move |_| queue_rebuild());
            }
        };
        let monitors = display.monitors();
        for monitor in monitors.iter::<gdk::Monitor>().flatten() {
            watch_geometry(&monitor);
        }
        monitors.connect_items_changed(move |monitors, position, _, added_count| {
            for index in position..position + added_count {
                if let Some(monitor) = monitors.item(index).and_downcast::<gdk::Monitor>() {
                    watch_geometry(&monitor);
                }
            }
            queue_rebuild();
        });
    }

    fn queue_rebuild(self: &Rc<Self>) {
        if let Some(timer) = self.rebuild_timer.take() {
            timer.remove();
        }
        if let Some(task) = self.rebuild_task.take() {
            task.abort();
        }
        let screen = Rc::downgrade(self);
        let timer = glib::timeout_add_local_once(REBUILD_DELAY, move || {
            if let Some(screen) = screen.upgrade() {
                screen.rebuild_timer.take();
                screen.rebuild();
            }
        });
        self.rebuild_timer.replace(Some(timer));
    }

    fn show_account(&self) {
        self.context
            .display_name
            .replace(self.account().display_name().to_owned());
    }

    fn rebuild(self: &Rc<Self>) {
        let monitors = self.read_monitor_backdrops();
        let default_keys: Vec<TextureKey> = monitors
            .iter()
            .filter(|(_, backdrop)| backdrop.is_none())
            .map(|(monitor, _)| self.default_wallpaper.load(read_monitor_size(monitor)))
            .collect();
        let screen = self.clone();
        let task = glib::spawn_future_local(async move {
            let loads = screen.default_wallpaper.wait_for_loads(&default_keys);
            let is_loaded = glib::future_with_timeout(WALLPAPER_WAIT, loads)
                .await
                .is_ok();
            screen.replace_surfaces(&monitors);
            if !is_loaded {
                screen.default_wallpaper.wait_for_loads(&default_keys).await;
                screen.show_default_wallpaper(&monitors);
            }
        });
        if let Some(previous_task) = self.rebuild_task.replace(Some(task)) {
            previous_task.abort();
        }
    }

    fn read_monitor_backdrops(&self) -> Vec<(gdk::Monitor, Option<Backdrop>)> {
        let Some(display) = gdk::Display::default() else {
            return Vec::new();
        };
        display
            .monitors()
            .iter::<gdk::Monitor>()
            .flatten()
            .filter(|monitor| monitor.is_valid() && monitor.geometry().width() > 0)
            .map(|monitor| {
                let backdrop = self
                    .appearance
                    .borrow()
                    .create_backdrop(&crate::connector(&monitor), read_monitor_size(&monitor));
                (monitor, backdrop)
            })
            .collect()
    }

    fn show_default_wallpaper(&self, monitors: &[(gdk::Monitor, Option<Backdrop>)]) {
        for (monitor, backdrop) in monitors {
            if backdrop.is_none() && monitor.is_valid() {
                let backdrop = self
                    .default_wallpaper
                    .create_backdrop(read_monitor_size(monitor));
                background::set_static_backdrop(&crate::connector(monitor), backdrop);
            }
        }
    }

    fn replace_surfaces(self: &Rc<Self>, monitors: &[(gdk::Monitor, Option<Backdrop>)]) {
        let surfaces: Vec<Rc<Surface>> = monitors
            .iter()
            .filter(|(monitor, _)| monitor.is_valid())
            .map(|(monitor, backdrop)| {
                let backdrop = backdrop.clone().unwrap_or_else(|| {
                    self.default_wallpaper
                        .create_backdrop(read_monitor_size(monitor))
                });
                self.create_surface(monitor, backdrop)
            })
            .collect();
        if let Some(timer) = self.first_frame_timer.take() {
            timer.remove();
        }
        if !surfaces.is_empty() && !self.has_drawn.get() {
            self.start_first_frame_timer();
        }
        let retired_surfaces = self.surfaces.replace(surfaces);
        glib::timeout_add_local_once(RETIRE_DELAY, move || {
            for surface in retired_surfaces {
                surface.destroy();
            }
        });
        self.context.focus_requested.notify();
    }

    fn start_first_frame_timer(self: &Rc<Self>) {
        let screen = Rc::downgrade(self);
        let timer = glib::timeout_add_local_once(FIRST_FRAME_TIMEOUT, move || {
            let Some(screen) = screen.upgrade() else {
                return;
            };
            screen.first_frame_timer.take();
            if !screen.has_drawn.get() {
                abort("no surface has drawn a frame");
            }
        });
        self.first_frame_timer.replace(Some(timer));
    }

    fn create_surface(self: &Rc<Self>, monitor: &gdk::Monitor, backdrop: Backdrop) -> Rc<Surface> {
        background::set_static_backdrop(&crate::connector(monitor), backdrop);
        let sources = SurfaceSources {
            theme: &self.theme,
            context: &self.context,
            wallpaper: &self.wallpaper,
            battery: &self.battery,
            xkb: &self.xkb,
            tray_bus: None,
        };
        let surface = Surface::new(monitor, &sources, self.create_callbacks(), false);
        let window = &surface.window;
        window.set_application(Some(&self.app));
        window.init_layer_shell();
        window.set_namespace(Some(NAMESPACE));
        window.set_monitor(Some(monitor));
        window.set_layer(Layer::Overlay);
        window.set_exclusive_zone(-1);
        for edge in [Edge::Left, Edge::Right, Edge::Top, Edge::Bottom] {
            window.set_anchor(edge, true);
        }
        window.set_keyboard_mode(KeyboardMode::Exclusive);
        let frame_count = Cell::new(0);
        window.add_tick_callback({
            let screen = Rc::downgrade(self);
            move |window, _| {
                window.queue_draw();
                frame_count.set(frame_count.get() + 1);
                if frame_count.get() < 2 {
                    return glib::ControlFlow::Continue;
                }
                if let Some(screen) = screen.upgrade() {
                    screen.has_drawn.set(true);
                }
                glib::ControlFlow::Break
            }
        });
        window.present();
        surface
    }

    fn create_callbacks(self: &Rc<Self>) -> SurfaceCallbacks {
        let weak = Rc::downgrade(self);
        SurfaceCallbacks {
            on_submit: Rc::new({
                let screen = weak.clone();
                move |_| {
                    if let Some(screen) = screen.upgrade() {
                        screen.submit();
                    }
                }
            }),
            on_suspend: Rc::new(session::suspend),
            on_power: Rc::new({
                let screen = weak.clone();
                move |target| {
                    if let Some(screen) = screen.upgrade() {
                        screen.press_power(target);
                    }
                }
            }),
            on_cancel: Some(Rc::new({
                let screen = weak.clone();
                move || {
                    if let Some(screen) = screen.upgrade() {
                        screen.cancel_question();
                    }
                }
            })),
            on_switch_layout: Some(Rc::new({
                let xkb = self.xkb.clone();
                move || xkb.cycle_layout()
            })),
            on_switch_user: (self.accounts.len() > 1).then(|| {
                Rc::new(move |step| {
                    if let Some(screen) = weak.upgrade() {
                        screen.switch_user(step);
                    }
                }) as Rc<dyn Fn(isize)>
            }),
        }
    }

    fn is_conversing(&self) -> bool {
        self.conversation.borrow().is_some()
    }

    fn switch_user(self: &Rc<Self>, step: isize) {
        if self.is_conversing() {
            return;
        }
        let count = self.accounts.len() as isize;
        let index = (self.account_index.get() as isize + step).rem_euclid(count) as usize;
        self.account_index.set(index);
        self.show_account();
        let appearance = UserAppearance::read(self.account());
        if let Err(error) = appearance.apply() {
            eprintln!("greeter: the appearance is incomplete: {error}");
        }
        self.appearance.replace(appearance);
        self.context.has_failed.set(false);
        self.show_messages(None, None);
        self.context.reset();
        self.load_theme();
        self.queue_rebuild();
    }

    fn press_power(self: &Rc<Self>, target: Target) {
        if self.context.is_in_progress.get() {
            return;
        }
        if config::value_bool("/lock/security/requirePasswordToPower", false) {
            self.context.toggle_target(target);
        } else {
            run_power(target);
        }
    }

    fn submit(self: &Rc<Self>) {
        if self.context.is_in_progress.get() {
            return;
        }
        let text = Secret::new(self.context.text.borrow().clone());
        self.context.question.replace(None);
        self.show_messages(None, None);
        let request = {
            let mut conversation = self.conversation.borrow_mut();
            match conversation.as_mut() {
                Some(conversation) => conversation.answer(text),
                None => {
                    let (new_conversation, request) =
                        Conversation::start(&self.account().name, text);
                    *conversation = Some(new_conversation);
                    request
                }
            }
        };
        self.send(request);
    }

    fn cancel_question(self: &Rc<Self>) {
        if self.context.is_in_progress.get() {
            return;
        }
        let request = self
            .conversation
            .borrow_mut()
            .as_mut()
            .map(Conversation::cancel);
        if let Some(request) = request {
            self.send(request);
        }
    }

    fn send(self: &Rc<Self>, request: Request) {
        let Some(mut connection) = self.connection.take() else {
            return;
        };
        self.context.is_in_progress.set(true);
        self.context.changed.notify();
        let screen = self.clone();
        glib::spawn_future_local(async move {
            let exchange = gio::spawn_blocking(move || {
                let response = connection.exchange(&request);
                (connection, response)
            })
            .await;
            let Ok((connection, response)) = exchange else {
                abort("the greetd client panicked");
            };
            screen.connection.replace(Some(connection));
            match response {
                Ok(response) => {
                    let action = screen
                        .conversation
                        .borrow_mut()
                        .as_mut()
                        .map(|conversation| conversation.handle(response));
                    if let Some(action) = action {
                        screen.act(action);
                    }
                }
                Err(error) => abort(&format!("greetd: {error}")),
            }
        });
    }

    fn act(self: &Rc<Self>, action: Action) {
        let (info_text, error_text) = self
            .conversation
            .borrow()
            .as_ref()
            .map(|conversation| (conversation.info_text(), conversation.error_text()))
            .unwrap_or_default();
        if !matches!(action, Action::Send(_)) {
            self.context.replace_text(String::new());
        }
        self.show_messages(info_text, error_text);
        match action {
            Action::Send(request) => self.send(request),
            Action::Ask(question) => {
                self.context.question.replace(Some(question));
                self.wait_for_input();
            }
            Action::Authenticated => self.run_target(),
            Action::Rejected => {
                self.conversation.replace(None);
                self.context.has_failed.set(true);
                self.wait_for_input();
                self.context.shake_requested.notify();
            }
            Action::Canceled => {
                self.conversation.replace(None);
                self.context.has_failed.set(false);
                self.context.question.replace(None);
                self.show_messages(None, None);
                self.context.reset();
                self.wait_for_input();
            }
            Action::Started => {
                let name = &self.account().name;
                if let Err(error) = lastuser::store(name) {
                    eprintln!("greeter: the user is not remembered: {error}");
                }
                process::exit_immediately(0);
            }
        }
    }

    fn run_target(self: &Rc<Self>) {
        let request = {
            let mut conversation = self.conversation.borrow_mut();
            let Some(conversation) = conversation.as_mut() else {
                return;
            };
            match self.context.target() {
                Target::Unlock => conversation.start_session(WaylandSession::read_hyprland()),
                target => {
                    run_power(target);
                    conversation.cancel()
                }
            }
        };
        self.send(request);
    }

    fn wait_for_input(&self) {
        self.context.is_in_progress.set(false);
        self.context.changed.notify();
        self.context.focus_requested.notify();
    }

    fn show_messages(&self, info_text: Option<String>, error_text: Option<String>) {
        self.context.info_message.replace(info_text);
        self.context.pam_message.replace(error_text);
        self.context.changed.notify();
    }
}

fn run_power(target: Target) {
    match target {
        Target::Poweroff => session::poweroff(),
        Target::Reboot => session::reboot(),
        Target::Unlock => {}
    }
}
