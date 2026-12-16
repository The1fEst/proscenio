use gtk4::{gio, glib};
use serde_json::Value;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

use crate::core::listeners::{Listeners, Subscription};
use crate::platform::hyprland::hypr::{self, Events};

const EVENTS: [&str; 26] = [
    "workspace",
    "workspacev2",
    "changeworkspaceid",
    "renameworkspace",
    "focusedmon",
    "focusedmonv2",
    "createworkspace",
    "createworkspacev2",
    "destroyworkspace",
    "destroyworkspacev2",
    "moveworkspace",
    "moveworkspacev2",
    "activespecial",
    "activespecialv2",
    "openwindow",
    "closewindow",
    "movewindow",
    "movewindowv2",
    "activewindow",
    "activewindowv2",
    "fullscreen",
    "monitoradded",
    "monitoraddedv2",
    "monitorremoved",
    "monitorremovedv2",
    "configreloaded",
];

#[derive(Default)]
pub struct Snapshot {
    pub monitors: Option<Vec<Value>>,
    pub workspaces: Option<Vec<Value>>,
    pub clients: Option<Vec<Value>>,
}

impl Snapshot {
    pub fn fetch() -> Self {
        let list = |command: &str| match hypr::json(command) {
            Some(Value::Array(items)) => Some(items),
            _ => None,
        };
        Snapshot {
            monitors: list("monitors"),
            workspaces: list("workspaces"),
            clients: list("clients"),
        }
    }
}

#[derive(Default)]
struct Inner {
    snapshot: RefCell<Rc<Snapshot>>,
    is_fetching: Cell<bool>,
    is_stale: Cell<bool>,
    listeners: Listeners,
}

#[derive(Clone)]
pub struct HyprState {
    inner: Rc<Inner>,
}

impl HyprState {
    pub fn new(events: &Events) -> Self {
        let state = HyprState {
            inner: Rc::new(Inner {
                snapshot: RefCell::new(Rc::new(Snapshot::fetch())),
                ..Inner::default()
            }),
        };
        events
            .subscribe({
                let state = state.clone();
                move |event, _| {
                    if EVENTS.contains(&event) {
                        state.refresh();
                    }
                }
            })
            .detach();
        state
    }

    pub fn snapshot(&self) -> Rc<Snapshot> {
        self.inner.snapshot.borrow().clone()
    }

    pub fn subscribe(&self, listener: impl Fn() + 'static) -> Subscription {
        self.inner.listeners.add(listener)
    }

    pub fn refresh(&self) {
        if self.inner.is_fetching.replace(true) {
            self.inner.is_stale.set(true);
            return;
        }
        let state = self.clone();
        glib::spawn_future_local(async move {
            let snapshot_result = gio::spawn_blocking(Snapshot::fetch).await;
            state.inner.is_fetching.set(false);
            if let Ok(snapshot) = snapshot_result {
                state.inner.snapshot.replace(Rc::new(snapshot));
                state.inner.listeners.notify();
            }
            if state.inner.is_stale.replace(false) {
                state.refresh();
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_workspace_that_changes_its_id_or_name_refreshes_the_snapshot() {
        assert!(EVENTS.contains(&"changeworkspaceid"));
        assert!(EVENTS.contains(&"renameworkspace"));
    }
}
