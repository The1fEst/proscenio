use crate::core::config;
use crate::platform::dbus::ipc::Ipc;
use crate::platform::system::desktop;

pub fn register(ipc: &Ipc) {
    ipc.add("terminal", "open", || {
        desktop::run_shell(&config::current().app_terminal)
    });
}
