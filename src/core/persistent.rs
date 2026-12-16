use serde_json::Value;
use std::cell::OnceCell;
use std::path::{Path, PathBuf};

thread_local! {
    static NEW_HYPRLAND_INSTANCE: OnceCell<bool> = const { OnceCell::new() };
}

pub fn is_new_hyprland_instance() -> bool {
    NEW_HYPRLAND_INSTANCE.with(|cell| {
        *cell.get_or_init(|| {
            let key = ["hyprlandInstanceSignature"];
            let previous_signature = read(&key)
                .and_then(|value| value.as_str().map(str::to_owned))
                .unwrap_or_default();
            let current_signature =
                std::env::var("HYPRLAND_INSTANCE_SIGNATURE").unwrap_or_default();
            write(&key, Value::from(current_signature.as_str()));
            previous_signature != current_signature
        })
    })
}

pub fn read(keys: &[&str]) -> Option<Value> {
    let text = std::fs::read_to_string(path()).ok()?;
    let mut node: Value = serde_json::from_str(&text).ok()?;
    for key in keys {
        node = node.get_mut(*key)?.take();
    }
    Some(node)
}

pub fn write(keys: &[&str], value: Value) {
    let path = path();
    let mut root = std::fs::read_to_string(&path)
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .filter(Value::is_object)
        .unwrap_or_else(|| Value::Object(Default::default()));
    let Some((last, sections)) = keys.split_last() else {
        return;
    };
    let mut node = &mut root;
    for section in sections {
        let Some(object) = node.as_object_mut() else {
            return;
        };
        node = object
            .entry(*section)
            .or_insert_with(|| Value::Object(Default::default()));
    }
    let Some(object) = node.as_object_mut() else {
        return;
    };
    object.insert((*last).to_owned(), value);
    write_root(&path, &root);
}

pub fn remove(key: &str) {
    let path = path();
    let root = std::fs::read_to_string(&path)
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok());
    let Some(mut root) = root else {
        return;
    };
    if root
        .as_object_mut()
        .is_some_and(|object| object.remove(key).is_some())
    {
        write_root(&path, &root);
    }
}

fn write_root(path: &Path, root: &Value) {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(text) = serde_json::to_string_pretty(root) {
        let _ = std::fs::write(path, text + "\n");
    }
}

fn path() -> PathBuf {
    crate::core::paths::state().join("states.json")
}
