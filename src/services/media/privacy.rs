use serde_json::Value;
use std::collections::{HashMap, HashSet};

use crate::core::process;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Application {
    pub name: String,
    pub icon: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VideoKind {
    Screen,
    Camera,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VideoUser {
    pub kind: VideoKind,
    pub application: Application,
    pub device: String,
}

pub fn read_video_users(on_users: impl FnOnce(Option<Vec<VideoUser>>) + 'static) {
    process::read_optional(&["pw-dump"], move |output| {
        let dump = output.and_then(|output| serde_json::from_str::<Value>(&output).ok());
        on_users(
            dump.filter(Value::is_array)
                .map(|dump| parse_video_users(&dump)),
        );
    });
}

fn parse_video_users(dump: &Value) -> Vec<VideoUser> {
    let objects = dump.as_array().map(Vec::as_slice).unwrap_or_default();
    let props = map_node_props(dump);
    let find_props = |id: &Value, class: &str| {
        id.as_u64()
            .and_then(|id| props.get(&id).copied())
            .filter(|props| props["media.class"] == class)
    };
    let read_text = |props: &Value, keys: &[&str]| {
        keys.iter()
            .find_map(|key| props[*key].as_str().filter(|value| !value.is_empty()))
            .unwrap_or_default()
            .to_owned()
    };
    let mut users: Vec<VideoUser> = Vec::new();
    for link in objects.iter().filter(|object| {
        object["type"] == "PipeWire:Interface:Link" && object["info"]["state"] == "active"
    }) {
        let (Some(source), Some(stream)) = (
            find_props(&link["info"]["output-node-id"], "Video/Source"),
            find_props(&link["info"]["input-node-id"], "Stream/Input/Video"),
        ) else {
            continue;
        };
        let user = VideoUser {
            kind: if is_camera(source) {
                VideoKind::Camera
            } else {
                VideoKind::Screen
            },
            application: Application {
                name: read_text(
                    stream,
                    &["application.name", "node.name", "node.description"],
                ),
                icon: read_text(
                    stream,
                    &["application.icon-name", "application.process.binary"],
                ),
            },
            device: read_text(source, &["node.description", "node.nick"]),
        };
        if !users.contains(&user) {
            users.push(user);
        }
    }
    users
}

pub fn read_sources_without_microphone(
    source_names: Vec<String>,
    on_sources: impl FnOnce(Vec<String>) + 'static,
) {
    process::read_optional(&["pw-dump"], move |output| {
        let dump = output.and_then(|output| serde_json::from_str::<Value>(&output).ok());
        on_sources(dump.map_or_else(Vec::new, |dump| {
            source_names
                .into_iter()
                .filter(|source_name| !is_fed_by_microphone(&dump, source_name))
                .collect()
        }));
    });
}

// A device behind a virtual source is found over links into each node and over `node.link-group`,
// which joins the two streams of a loopback or a filter that no link connects. A node with neither
// that is not known to be silent counts as a microphone.
fn is_fed_by_microphone(dump: &Value, source_name: &str) -> bool {
    let nodes = map_node_props(dump);
    let links: Vec<(u64, u64)> = dump
        .as_array()
        .into_iter()
        .flatten()
        .filter(|object| object["type"] == "PipeWire:Interface:Link")
        .filter_map(|link| {
            Some((
                link["info"]["output-node-id"].as_u64()?,
                link["info"]["input-node-id"].as_u64()?,
            ))
        })
        .collect();
    let Some((&source_id, _)) = nodes
        .iter()
        .find(|(_, props)| props["node.name"] == source_name)
    else {
        return true;
    };
    let mut pending_ids = vec![source_id];
    let mut visited_ids = HashSet::new();
    while let Some(id) = pending_ids.pop() {
        if !visited_ids.insert(id) {
            continue;
        }
        let Some(props) = nodes.get(&id) else {
            return true;
        };
        let class = props["media.class"].as_str().unwrap_or_default();
        if props["device.api"].is_string() && class != "Audio/Sink" {
            return true;
        }
        let link_group = &props["node.link-group"];
        let feeder_ids: Vec<u64> = links
            .iter()
            .filter(|(_, input_id)| *input_id == id)
            .map(|(output_id, _)| *output_id)
            .chain(
                nodes
                    .iter()
                    .filter(|(peer_id, peer)| {
                        **peer_id != id
                            && !link_group.is_null()
                            && peer["node.link-group"] == *link_group
                    })
                    .map(|(peer_id, _)| *peer_id),
            )
            .collect();
        let is_silent_origin = class == "Audio/Sink"
            || class.starts_with("Stream/Output/Audio")
            || props["factory.name"] == "support.null-audio-sink";
        if feeder_ids.is_empty() && !is_silent_origin {
            return true;
        }
        pending_ids.extend(feeder_ids);
    }
    false
}

fn map_node_props(dump: &Value) -> HashMap<u64, &Value> {
    dump.as_array()
        .into_iter()
        .flatten()
        .filter(|object| object["type"] == "PipeWire:Interface:Node")
        .filter_map(|node| Some((node["id"].as_u64()?, node.pointer("/info/props")?)))
        .collect()
}

fn is_camera(props: &Value) -> bool {
    props["media.role"] == "Camera"
        || matches!(props["device.api"].as_str(), Some("v4l2" | "libcamera"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn node(id: u64, class: &str) -> Value {
        json!({"id": id, "type": "PipeWire:Interface:Node", "info": {"props": {"media.class": class}}})
    }

    fn link(from: u64, to: u64) -> Value {
        json!({"type": "PipeWire:Interface:Link", "info": {"output-node-id": from, "input-node-id": to, "state": "active"}})
    }

    fn with_state(mut link: Value, state: &str) -> Value {
        link["info"]["state"] = state.into();
        link
    }

    fn video_dump() -> Vec<Value> {
        vec![
            json!({"id": 1, "type": "PipeWire:Interface:Node", "info": {"props": {"media.class": "Video/Source", "node.name": "xdph-streaming-abc"}}}),
            json!({"id": 2, "type": "PipeWire:Interface:Node", "info": {"props": {"media.class": "Video/Source", "device.api": "v4l2", "node.description": "Integrated Camera"}}}),
            json!({"id": 3, "type": "PipeWire:Interface:Node", "info": {"props": {"media.class": "Stream/Input/Video", "application.name": "OBS Studio", "application.icon-name": "com.obsproject.Studio"}}}),
            json!({"id": 4, "type": "PipeWire:Interface:Node", "info": {"props": {"media.class": "Stream/Input/Video", "node.name": "brave", "application.process.binary": "brave"}}}),
            node(5, "Audio/Source"),
            link(1, 3),
            link(2, 4),
            link(2, 3),
        ]
    }

    #[test]
    fn video_links_name_the_application_reading_each_source() {
        let user = |kind, name: &str, icon: &str, device: &str| VideoUser {
            kind,
            application: Application {
                name: name.to_owned(),
                icon: icon.to_owned(),
            },
            device: device.to_owned(),
        };
        assert_eq!(
            parse_video_users(&Value::from(video_dump())),
            [
                user(VideoKind::Screen, "OBS Studio", "com.obsproject.Studio", ""),
                user(VideoKind::Camera, "brave", "brave", "Integrated Camera"),
                user(
                    VideoKind::Camera,
                    "OBS Studio",
                    "com.obsproject.Studio",
                    "Integrated Camera"
                ),
            ]
        );
    }

    #[test]
    fn a_virtual_source_is_a_microphone_only_with_a_device_behind_it() {
        let build_node = |id: u64, props: Value| json!({"id": id, "type": "PipeWire:Interface:Node", "info": {"props": props}});
        let build_null_node = |id, class: &str, name: &str| {
            build_node(
                id,
                json!({"media.class": class, "node.name": name, "factory.name": "support.null-audio-sink"}),
            )
        };
        let build_grouped_node = |id, class: &str, name: &str, link_group: &str| {
            build_node(
                id,
                json!({"media.class": class, "node.name": name, "node.link-group": link_group}),
            )
        };
        let dump = Value::from(vec![
            build_node(
                1,
                json!({"media.class": "Audio/Source", "node.name": "microphone", "device.api": "alsa"}),
            ),
            build_node(
                2,
                json!({"media.class": "Audio/Sink", "node.name": "speakers", "device.api": "alsa"}),
            ),
            build_node(
                3,
                json!({"media.class": "Stream/Output/Audio", "node.name": "music"}),
            ),
            link(3, 2),
            build_null_node(10, "Audio/Source/Virtual", "effects_source"),
            build_node(11, json!({"node.name": "noise_filter"})),
            link(1, 11),
            with_state(link(11, 10), "paused"),
            build_grouped_node(20, "Audio/Source", "remapped_microphone", "remap-1"),
            build_grouped_node(21, "Stream/Input/Audio", "remap_capture", "remap-1"),
            link(1, 21),
            build_grouped_node(30, "Audio/Source", "remapped_speakers", "remap-2"),
            build_grouped_node(31, "Stream/Input/Audio", "speakers_capture", "remap-2"),
            link(2, 31),
            build_null_node(40, "Audio/Sink", "mix_sink"),
            build_grouped_node(41, "Stream/Input/Audio", "loopback_capture", "loopback-1"),
            build_grouped_node(42, "Stream/Output/Audio", "loopback_playback", "loopback-1"),
            link(1, 41),
            link(42, 40),
            build_null_node(43, "Audio/Source/Virtual", "mixed_source"),
            link(40, 43),
            build_null_node(50, "Audio/Source/Virtual", "silent_source"),
            build_node(
                60,
                json!({"media.class": "Audio/Source", "node.name": "network_source"}),
            ),
        ]);
        let cases = [
            ("microphone", true),
            ("effects_source", true),
            ("remapped_microphone", true),
            ("remapped_speakers", false),
            ("mixed_source", true),
            ("silent_source", false),
            ("network_source", true),
            ("missing_source", true),
        ];
        for (source_name, is_microphone) in cases {
            assert_eq!(
                is_fed_by_microphone(&dump, source_name),
                is_microphone,
                "{source_name}"
            );
        }
    }

    #[test]
    fn inactive_and_non_video_links_name_no_video_user() {
        let mut dump = video_dump();
        dump.retain(|object| object["type"] != "PipeWire:Interface:Link");
        dump.extend([with_state(link(1, 3), "paused"), link(5, 3), link(1, 5)]);
        assert_eq!(parse_video_users(&Value::from(dump)), []);
        assert_eq!(parse_video_users(&Value::Null), []);
    }
}
