use gtk4::prelude::*;
use gtk4_layer_shell::{Layer, LayerShell};
use serde_json::Value;
use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;

use crate::core::listeners::{Listeners, Subscription};
use crate::services::hyprland::hyprstate::{HyprState, Snapshot};

#[derive(Clone)]
pub struct Fullscreen {
    covered_monitors: Rc<RefCell<HashSet<String>>>,
    listeners: Rc<Listeners>,
}

impl Fullscreen {
    pub fn new(hypr: &HyprState) -> Self {
        let fullscreen = Fullscreen {
            covered_monitors: Rc::new(RefCell::new(find_covered_monitors(&hypr.snapshot()))),
            listeners: Rc::default(),
        };
        hypr.subscribe({
            let fullscreen = fullscreen.clone();
            let hypr = hypr.clone();
            move || fullscreen.refresh(&hypr.snapshot())
        })
        .detach();
        fullscreen
    }

    pub fn covers(&self, monitor: &str) -> bool {
        self.covered_monitors.borrow().contains(monitor)
    }

    pub fn subscribe(&self, listener: impl Fn() + 'static) -> Subscription {
        self.listeners.add(listener)
    }

    pub fn sync_layer(&self, monitor: &str, window: &gtk4::ApplicationWindow) -> Subscription {
        let apply_layer = {
            let covered_monitors = self.covered_monitors.clone();
            let monitor = monitor.to_owned();
            let window = window.downgrade();
            move || {
                if let Some(window) = window.upgrade() {
                    window.set_layer(choose_layer(covered_monitors.borrow().contains(&monitor)));
                }
            }
        };
        apply_layer();
        self.subscribe(apply_layer)
    }

    fn refresh(&self, snapshot: &Snapshot) {
        let covered_monitors = find_covered_monitors(snapshot);
        if *self.covered_monitors.borrow() == covered_monitors {
            return;
        }
        self.covered_monitors.replace(covered_monitors);
        self.listeners.notify();
    }
}

// Hyprland does not draw a top layer surface mapped over a fullscreen window.
pub fn choose_layer(is_overlaid: bool) -> Layer {
    if is_overlaid {
        Layer::Overlay
    } else {
        Layer::Top
    }
}

fn find_covered_monitors(snapshot: &Snapshot) -> HashSet<String> {
    let (Some(monitors), Some(clients)) = (&snapshot.monitors, &snapshot.clients) else {
        return HashSet::new();
    };
    monitors
        .iter()
        .filter_map(|monitor| {
            let name = monitor.get("name").and_then(Value::as_str)?;
            clients
                .iter()
                .any(|client| {
                    client.get("fullscreen").and_then(Value::as_i64) == Some(2)
                        && is_on_shown_workspace(monitor, client)
                })
                .then(|| name.to_owned())
        })
        .collect()
}

pub fn is_on_shown_workspace(monitor: &Value, client: &Value) -> bool {
    let shown_special_name = monitor
        .pointer("/specialWorkspace/name")
        .and_then(Value::as_str)
        .filter(|name| !name.is_empty());
    if shown_special_name.is_some()
        && client.pointer("/workspace/name").and_then(Value::as_str) == shown_special_name
    {
        return true;
    }
    let (Some(active_workspace), Some(workspace)) =
        (monitor.get("activeWorkspace"), client.get("workspace"))
    else {
        return false;
    };
    let read_id = |workspace: &Value| workspace.get("id").and_then(Value::as_i64);
    match (read_id(active_workspace), read_id(workspace)) {
        (Some(active_id), Some(id)) => active_id == id,
        // A workspace with a name in place of a number has no id.
        (None, None) => active_workspace
            .get("name")
            .is_some_and(|name| workspace.get("name") == Some(name)),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_a_window_over_a_fullscreen_one_goes_to_the_overlay_layer() {
        assert_eq!(
            [false, true].map(choose_layer),
            [Layer::Top, Layer::Overlay]
        );
    }

    #[test]
    fn a_monitor_is_covered_by_a_real_fullscreen_window_on_its_active_workspace() {
        let snapshot = Snapshot {
            monitors: Some(vec![
                json!({"name": "DP-1", "activeWorkspace": {"id": 1}}),
                json!({"name": "DP-2", "activeWorkspace": {"id": 2}}),
                json!({"name": "HDMI-A-1", "activeWorkspace": {"id": 3}}),
            ]),
            clients: Some(vec![
                json!({"fullscreen": 2, "workspace": {"id": 1}}),
                json!({"fullscreen": 1, "workspace": {"id": 2}}),
                json!({"fullscreen": 2, "workspace": {"id": 4}}),
            ]),
            ..Snapshot::default()
        };
        assert_eq!(
            find_covered_monitors(&snapshot),
            HashSet::from(["DP-1".to_owned()])
        );
        let unread_snapshot = Snapshot {
            clients: None,
            ..snapshot
        };
        assert!(find_covered_monitors(&unread_snapshot).is_empty());
    }

    #[test]
    fn a_fullscreen_window_on_a_named_workspace_covers_the_monitor_that_shows_it() {
        let build_workspace = |name: &str| json!({"address": name, "type": "normal", "name": name});
        let snapshot = Snapshot {
            monitors: Some(vec![
                json!({"name": "DP-1", "activeWorkspace": build_workspace("games test")}),
                json!({"name": "DP-2", "activeWorkspace": build_workspace("web")}),
                json!({"name": "HDMI-A-1", "activeWorkspace": {"id": 3, "name": "3"}}),
            ]),
            clients: Some(vec![
                json!({"fullscreen": 2, "workspace": build_workspace("games test")}),
                json!({"fullscreen": 2, "workspace": build_workspace("chat")}),
                json!({"fullscreen": 2, "workspace": {"id": 5, "name": "web"}}),
            ]),
            ..Snapshot::default()
        };
        assert_eq!(
            find_covered_monitors(&snapshot),
            HashSet::from(["DP-1".to_owned()])
        );
    }

    #[test]
    fn a_fullscreen_window_on_a_shown_special_workspace_covers_its_monitor() {
        let empty_workspace = json!({"address": "", "type": "", "name": ""});
        let snapshot = Snapshot {
            monitors: Some(vec![
                json!({"name": "DP-1", "activeWorkspace": {"id": 1}, "specialWorkspace": {
                    "address": "special:games", "type": "special", "name": "special:games"}}),
                json!({"name": "DP-2", "activeWorkspace": {"id": 2}, "specialWorkspace": empty_workspace}),
                json!({"name": "HDMI-A-1", "activeWorkspace": {"id": 3}, "specialWorkspace": {
                    "address": "special:other", "type": "special", "name": "special:other"}}),
            ]),
            clients: Some(vec![
                json!({"fullscreen": 2, "workspace": {
                    "address": "special:games", "type": "special", "name": "special:games"}}),
                json!({"fullscreen": 2, "workspace": {
                    "address": "special:hidden", "type": "special", "name": "special:hidden"}}),
            ]),
            ..Snapshot::default()
        };
        assert_eq!(
            find_covered_monitors(&snapshot),
            HashSet::from(["DP-1".to_owned()])
        );
    }
}
