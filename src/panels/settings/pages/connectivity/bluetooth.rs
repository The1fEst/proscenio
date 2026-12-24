use gtk4::prelude::*;
use gtk4::{gio, glib};
use std::any::Any;
use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use crate::core::config;
use crate::core::i18n::{tr, trf};
use crate::core::tools;
use crate::panels::notifications::list::Placeholder;
use crate::panels::settings::content::{Context, Page};
use crate::panels::settings::pages::desktop::power::{note, show_result};
use crate::platform::dbus;
use crate::services::network::bluez::{Bluez, Device, Setup, friendly_order};
use crate::ui::shapes::Shape;
use crate::ui::theme::pixel_size;
use crate::ui::widgets::display::text;
use crate::ui::widgets::input::controls::icon_button;
use crate::ui::widgets::layout::centered::Centered;
use crate::ui::widgets::layout::row::Row;

const PLACEHOLDER_HEIGHT: i32 = 220;
const ROW_HEIGHT: i32 = 56;
const ROW_START: i32 = 12;
const ROW_END: i32 = 8;
const ROW_SPACING: i32 = 10;
const SEARCHING_MARGIN: i32 = 8;
const DISCOVERY_RETRY_INTERVAL: Duration = Duration::from_secs(1);
const BLUEZ: &str = "org.bluez";
const MPRIS_PROXY_UNIT: &str = "mpris-proxy.service";
const MPRIS_PROXY_DISABLE_COMMAND: &str = "systemctl --user disable --now mpris-proxy.service";
const SYSTEMD: &str = "org.freedesktop.systemd1";
const SYSTEMD_PATH: &str = "/org/freedesktop/systemd1";
const SYSTEMD_TIMEOUT_MILLIS: i32 = 2000;
const NO_BLUEZ: &str = "BlueZ is not on the system bus, so there is no Bluetooth. It comes with the bluez package and runs as bluetooth.service.";

struct Looking {
    bluez: Bluez,
    source: Option<glib::SourceId>,
}

impl Drop for Looking {
    fn drop(&mut self) {
        if let Some(source) = self.source.take() {
            source.remove();
        }
        self.bluez.set_discovering(false);
    }
}

type Shown = Option<(Vec<Device>, Option<String>, Option<String>, Vec<String>)>;

pub fn build(context: &Context) -> Rc<Page> {
    let page = Page::new(&context.theme, true);
    let controls = page.section("", "");
    if !tools::has_system_service(BLUEZ) {
        page.notice(&controls, "info", &tr(NO_BLUEZ));
        return page;
    }
    let bluez = context.services.bluez.clone();
    let setup = Setup::new(&bluez);

    let bluetooth_switch = page.switch(&controls, "bluetooth", &tr("Bluetooth"), {
        let bluez = bluez.clone();
        move |is_on| {
            if bluez.is_powered.get() != is_on {
                bluez.set_powered(is_on);
            }
        }
    });
    bluetooth_switch.bind({
        let bluez = bluez.clone();
        move || bluez.is_powered.get()
    });
    page.config_switch(
        &controls,
        "headphones",
        &tr("Headset media buttons"),
        config::BLUETOOTH_MEDIA_BUTTONS,
        true,
    );
    let proxy_notice = page.notice(
        &controls,
        "warning",
        &trf(
            "mpris-proxy.service is running and registers duplicate Bluetooth players. Turn it off with %1",
            &[MPRIS_PROXY_DISABLE_COMMAND],
        ),
    );
    proxy_notice.set_visible(false);
    let show_proxy_notice = {
        let session = context.services.session_bus.clone();
        move || {
            proxy_notice.set_visible(false);
            let is_on = || config::value_bool(config::BLUETOOTH_MEDIA_BUTTONS, true);
            let Some(session) = session.clone().filter(|_| is_on()) else {
                return;
            };
            let proxy_notice = proxy_notice.clone();
            glib::spawn_future_local(async move {
                let is_proxy_active = is_mpris_proxy_active(&session).await;
                proxy_notice.set_visible(is_proxy_active && is_on());
            });
        }
    };
    show_proxy_notice();
    page.watch(config::BLUETOOTH_MEDIA_BUTTONS, show_proxy_notice);

    let missing_placeholder = placeholder(
        &page,
        &tr("No Bluetooth Found"),
        &tr("Plug in a dongle to use Bluetooth"),
    );
    let off_placeholder = placeholder(
        &page,
        &tr("Bluetooth Turned Off"),
        &tr("Turn on to connect devices and receive file transfers"),
    );

    let (devices_section, loading_indicator) = page.busy_section("devices", &tr("Devices"));
    let searching_label = text::styled(&tr("Searching for devices…"));
    text::set_color(&searching_label, "colSubtext");
    searching_label.set_xalign(0.0);
    searching_label.set_margin_start(SEARCHING_MARGIN);
    devices_section.append(&searching_label);
    let agent_error_label = note("colError");
    devices_section.append(&agent_error_label);
    let show_agent_error = {
        let agent = Rc::downgrade(&context.services.bluez_agent);
        let label = agent_error_label.downgrade();
        move || {
            if let Some(agent) = agent.upgrade() {
                show_result(&label, agent.registration_error().map_or(Ok(()), Err));
            }
        }
    };
    show_agent_error();
    page.keep(context.services.bluez_agent.subscribe(show_agent_error));
    let rows = gtk4::Box::new(gtk4::Orientation::Vertical, 4);
    devices_section.append(&rows);

    let discovery = Rc::new(RefCell::new(Looking {
        bluez: bluez.clone(),
        source: None,
    }));
    let last_state: RefCell<Shown> = RefCell::new(None);
    let owned_items: RefCell<Vec<Box<dyn Any>>> = RefCell::new(Vec::new());
    let show_state = {
        let bluez = bluez.clone();
        let setup = Rc::downgrade(&setup);
        let page = Rc::downgrade(&page);
        let controls_card = controls.parent();
        let devices_card = devices_section.parent();
        let discovery = Rc::downgrade(&discovery);
        move || {
            let (Some(setup), Some(page), Some(discovery)) =
                (setup.upgrade(), page.upgrade(), discovery.upgrade())
            else {
                return;
            };
            let (is_available, is_enabled) = (bluez.is_available.get(), bluez.is_powered.get());
            if let Some(controls_card) = &controls_card {
                controls_card.set_visible(is_available);
            }
            missing_placeholder.set_visible(!is_available);
            off_placeholder.set_visible(is_available && !is_enabled);
            if let Some(devices_card) = &devices_card {
                devices_card.set_visible(is_available && is_enabled);
            }
            let is_discovering = bluez.is_discovering.get();
            loading_indicator.area.set_visible(is_discovering);
            loading_indicator.set_loading(is_discovering);
            bluetooth_switch.refresh();

            let should_discover = is_available && is_enabled && !setup.is_busy();
            let mut discovery = discovery.borrow_mut();
            match (should_discover, discovery.source.is_some()) {
                (true, false) => {
                    let bluez = bluez.clone();
                    let start_discovery = move || {
                        if !bluez.is_discovering.get() {
                            bluez.set_discovering(true);
                        }
                    };
                    start_discovery();
                    discovery.source = Some(glib::timeout_add_local(
                        DISCOVERY_RETRY_INTERVAL,
                        move || {
                            start_discovery();
                            glib::ControlFlow::Continue
                        },
                    ));
                }
                (false, true) => {
                    if let Some(source) = discovery.source.take() {
                        source.remove();
                    }
                    bluez.set_discovering(false);
                }
                _ => {}
            }
            drop(discovery);

            let list = friendly_order(&bluez.devices.borrow());
            let current_state = (
                list,
                setup.pairing_path.borrow().clone(),
                setup.connecting_path.borrow().clone(),
                setup.refused_paths.borrow().clone(),
            );
            if last_state.borrow().as_ref() == Some(&current_state) {
                return;
            }
            searching_label.set_visible(current_state.0.is_empty());
            while let Some(child) = rows.first_child() {
                rows.remove(&child);
            }
            let mut items = owned_items.borrow_mut();
            items.clear();
            for device in &current_state.0 {
                items.push(row(&page, &setup, &bluez, &rows, device));
            }
            last_state.replace(Some(current_state));
        }
    };
    let show_state = Rc::new(show_state);
    show_state();
    page.keep(bluez.subscribe({
        let show_state = Rc::downgrade(&show_state);
        move || {
            if let Some(show_state) = show_state.upgrade() {
                show_state();
            }
        }
    }));
    setup.connect_changed({
        let show_state = Rc::downgrade(&show_state);
        move || {
            if let Some(show_state) = show_state.upgrade() {
                show_state();
            }
        }
    });
    page.keep(show_state);
    page.keep(discovery);
    page.keep(setup);
    page
}

async fn is_mpris_proxy_active(session: &gio::DBusConnection) -> bool {
    let Ok(reply) = session
        .call_future(
            Some(SYSTEMD),
            SYSTEMD_PATH,
            "org.freedesktop.systemd1.Manager",
            "GetUnit",
            Some(&(MPRIS_PROXY_UNIT,).to_variant()),
            None,
            gio::DBusCallFlags::NONE,
            SYSTEMD_TIMEOUT_MILLIS,
        )
        .await
    else {
        return false;
    };
    let Some(unit) = reply
        .try_child_value(0)
        .and_then(|value| value.get::<glib::variant::ObjectPath>())
    else {
        return false;
    };
    dbus::string_property(
        session,
        SYSTEMD,
        unit.as_str(),
        "org.freedesktop.systemd1.Unit",
        "ActiveState",
    )
    .await
    .is_some_and(|state| state == "active")
}

fn placeholder(page: &Page, title: &str, description: &str) -> gtk4::CenterBox {
    let placeholder = Placeholder::build(
        &page.theme,
        "bluetooth_disabled",
        Some(title),
        Some(description),
        Shape::Clover4Leaf,
    );
    let holder = gtk4::CenterBox::new();
    holder.set_orientation(gtk4::Orientation::Vertical);
    holder.set_size_request(-1, PLACEHOLDER_HEIGHT);
    holder.set_center_widget(Some(&placeholder.widget));
    holder.set_visible(false);
    page.append(&holder);
    page.keep(placeholder);
    holder
}

fn row(
    page: &Page,
    setup: &Rc<Setup>,
    bluez: &Bluez,
    parent: &gtk4::Box,
    device: &Device,
) -> Box<dyn Any> {
    let is_pairing = setup.pairing_path.borrow().as_deref() == Some(device.path.as_str());
    let is_connecting = setup.connecting_path.borrow().as_deref() == Some(device.path.as_str());
    let is_refused = setup.refused_paths.borrow().contains(&device.path);

    let card = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
    card.add_css_class("settings-row-card");
    card.set_size_request(-1, ROW_HEIGHT);
    let content = Row::new(ROW_SPACING);
    content.set_margin_start(ROW_START);
    content.set_margin_end(ROW_END);
    content.set_hexpand(true);

    let symbol = text::symbol(
        if device.icon.is_empty() {
            "bluetooth"
        } else {
            "bluetooth_connected"
        },
        pixel_size::LARGER as f64,
    );
    text::set_color(&symbol, "colOnLayer2");
    content.append(&Centered::integral(&symbol));

    let lines = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    lines.set_hexpand(true);
    lines.set_valign(gtk4::Align::Center);
    let name = text::styled(if device.name.is_empty() {
        &device.address
    } else {
        &device.name
    });
    text::set_color(&name, "colOnLayer2");
    name.set_xalign(0.0);
    name.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    lines.append(&Centered::filling_width(&name));
    let status = text::styled_sized(
        &if is_pairing {
            tr("Pairing…")
        } else if is_connecting {
            tr("Connecting…")
        } else if device.is_connected {
            tr("Connected")
        } else if is_refused {
            tr("Could not connect. Wake the device and try again")
        } else if device.is_paired {
            tr("Paired")
        } else {
            tr("Not set up")
        },
        pixel_size::SMALLER,
    );
    text::set_color(&status, if is_refused { "colError" } else { "colSubtext" });
    status.set_xalign(0.0);
    status.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    lines.append(&Centered::filling_width(&status));
    content.append(&lines);

    if device.is_paired {
        let (forget_button, _) = icon_button(&page.theme, "delete", true, &tr("Forget"));
        forget_button.connect_clicked({
            let bluez = bluez.clone();
            let path = device.path.clone();
            move |_| bluez.forget(&path)
        });
        content.append(&forget_button);
    }

    let (icon, label) = match (device.is_paired, device.is_connected) {
        (false, _) => ("link", tr("Pair")),
        (true, true) => ("bluetooth_disabled", tr("Disconnect")),
        (true, false) => ("bluetooth", tr("Connect")),
    };
    let (action_button, _) = icon_button(&page.theme, icon, true, &label);
    action_button.set_sensitive(!is_pairing && !is_connecting);
    action_button.connect_clicked({
        let setup = Rc::downgrade(setup);
        let bluez = bluez.clone();
        let (path, is_paired, is_connected) =
            (device.path.clone(), device.is_paired, device.is_connected);
        move |_| {
            let Some(setup) = setup.upgrade() else {
                return;
            };
            match (is_paired, is_connected) {
                (false, _) => setup.pair(&path),
                (true, true) => bluez.set_device_connected(&path, false),
                (true, false) => setup.connect(&path),
            }
        }
    });
    content.append(&action_button);
    card.append(&content);
    parent.append(&card);
    Box::new(card)
}
