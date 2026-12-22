use serde_json::Value;
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use super::parse_percent;
use crate::platform::dbus::ipc::Ipc;
use crate::platform::hyprland::hypr;
use crate::services::media::appvolume::AppVolumeStepper;
use crate::services::media::audio::Audio;

const STEP: f64 = 0.02;
const FINE_STEP: f64 = 0.01;
const FINE_STEP_LIMIT: f64 = 0.1;

fn find_next_volume(level: f64, should_raise: bool) -> Option<f64> {
    let step = if level < FINE_STEP_LIMIT {
        FINE_STEP
    } else {
        STEP
    };
    if should_raise {
        (level < 1.0).then(|| (level + step).min(1.0))
    } else {
        (level > 0.0).then(|| (level - step).max(0.0))
    }
}

fn step_volume(audio: &Audio, should_raise: bool) {
    if let Some(volume) = find_next_volume(audio.sink_volume.get(), should_raise) {
        audio.set_sink_volume(volume);
    }
}

fn find_window_class(window: &Value) -> Option<String> {
    let class = window.get("class").and_then(Value::as_str)?;
    (!class.is_empty()).then(|| class.to_lowercase())
}

fn register_focused_steps(ipc: &Ipc, audio: &Option<Audio>) {
    let steppers: Rc<RefCell<HashMap<String, Rc<AppVolumeStepper>>>> = Rc::default();
    for (name, is_raise) in [("incrementFocused", true), ("decrementFocused", false)] {
        let (audio, steppers) = (audio.clone(), steppers.clone());
        ipc.add("audio", name, move || {
            let Some(audio) = &audio else {
                return;
            };
            let window = hypr::json("activewindow");
            let Some(class) = window.as_ref().and_then(find_window_class) else {
                return;
            };
            let stepper = steppers
                .borrow_mut()
                .entry(class.clone())
                .or_insert_with(|| {
                    let service = audio.clone();
                    AppVolumeStepper::new(audio.clone(), class, move |app_volume| {
                        service.announce_app_volume(&app_volume);
                    })
                })
                .clone();
            stepper.step(is_raise);
        });
    }
}

pub fn register(ipc: &Ipc, audio: &Option<Audio>) {
    let add = |name: &'static str, act: fn(&Audio)| {
        let audio = audio.clone();
        ipc.add("audio", name, move || {
            if let Some(audio) = &audio {
                act(audio);
            }
        });
    };
    add("increment", |audio| step_volume(audio, true));
    add("decrement", |audio| step_volume(audio, false));
    register_focused_steps(ipc, audio);
    add("toggleMute", |audio| audio.toggle_sink_mute());
    add("toggleMicrophoneMute", |audio| audio.toggle_source_mute());
    ipc.add_with("audio", "setVolume", &["percent: string"], {
        let audio = audio.clone();
        move |arguments| {
            if let (Some(audio), Some(percent)) = (&audio, parse_percent(&arguments[0])) {
                audio.set_sink_volume(f64::from(percent) / 100.0);
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_window_with_a_class_names_an_app() {
        for (window, expected) in [
            (
                serde_json::json!({"class": "Brave-Origin"}),
                Some("brave-origin"),
            ),
            (serde_json::json!({"class": ""}), None),
            (serde_json::json!({}), None),
        ] {
            assert_eq!(find_window_class(&window).as_deref(), expected, "{window}");
        }
    }

    #[test]
    fn a_step_is_finer_below_10_percent_and_stops_at_the_ends() {
        let cases = [
            (0.5, true, Some(52)),
            (0.5, false, Some(48)),
            (0.05, true, Some(6)),
            (0.05, false, Some(4)),
            (0.995, true, Some(100)),
            (0.005, false, Some(0)),
            (1.0, true, None),
            (1.3, true, None),
            (0.0, false, None),
        ];
        for (level, should_raise, expected) in cases {
            let percent =
                find_next_volume(level, should_raise).map(|volume| (volume * 100.0).round());
            assert_eq!(percent, expected.map(f64::from), "{level} {should_raise}");
        }
    }
}
