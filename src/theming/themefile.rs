use serde_json::Value;
use std::path::Path;
use std::sync::Mutex;

pub const THEME_FILE: &str = "theme.json";
static WRITE_LOCK: Mutex<()> = Mutex::new(());

pub fn write(dir: &Path, theme: &Value) -> std::io::Result<()> {
    let _guard = WRITE_LOCK.lock().unwrap_or_else(|error| error.into_inner());
    let mut text = serde_json::to_string_pretty(theme)?;
    text.push('\n');
    let temporary_path = dir.join(format!("{THEME_FILE}.tmp"));
    std::fs::write(&temporary_path, text)?;
    std::fs::rename(&temporary_path, dir.join(THEME_FILE)).inspect_err(|_| {
        let _ = std::fs::remove_file(&temporary_path);
    })
}
