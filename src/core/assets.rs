macro_rules! asset {
    ($path:literal) => {
        include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/assets/", $path))
    };
}

macro_rules! text_asset {
    ($path:literal) => {
        include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/assets/", $path))
    };
}

pub const CAVA: &str = text_asset!("cava.conf");
pub const KITTY_THEME: &str = text_asset!("terminal/kitty-theme.conf");
pub const TERMINAL_SEQUENCES: &str = text_asset!("terminal/sequences.txt");
pub const TERMINAL_SCHEME: &str = text_asset!("terminal/scheme-base.json");
pub const LOGO: &str = text_asset!("icons/proscenio.svg");
pub const PALETTE_TEMPLATE: &str = text_asset!("templates/colors.json");
pub const HYPRLAND_TEMPLATE: &str = text_asset!("templates/hyprland/colors.lua");
pub const HYPRLOCK_TEMPLATE: &str = text_asset!("templates/hyprland/hyprlock-colors.conf");
pub const HYPRTOOLKIT_TEMPLATE: &str = text_asset!("templates/hyprland/hyprtoolkit.conf");
pub const GTK3_TEMPLATE: &str = text_asset!("templates/gtk-3.0/gtk.css");
pub const GTK4_TEMPLATE: &str = text_asset!("templates/gtk-4.0/gtk.css");
pub const FUZZEL_TEMPLATE: &str = text_asset!("templates/fuzzel/fuzzel_theme.ini");

const ICONS: [(&str, &[u8]); 13] = [
    ("arch-symbolic", asset!("icons/arch-symbolic.svg")),
    ("cachyos-symbolic", asset!("icons/cachyos-symbolic.svg")),
    (
        "cloudflare-dns-symbolic",
        asset!("icons/cloudflare-dns-symbolic.svg"),
    ),
    ("debian-symbolic", asset!("icons/debian-symbolic.svg")),
    (
        "endeavouros-symbolic",
        asset!("icons/endeavouros-symbolic.svg"),
    ),
    ("fedora-symbolic", asset!("icons/fedora-symbolic.svg")),
    ("gentoo-symbolic", asset!("icons/gentoo-symbolic.svg")),
    ("linux-symbolic", asset!("icons/linux-symbolic.svg")),
    ("manjaro-symbolic", asset!("icons/manjaro-symbolic.svg")),
    ("nixos-symbolic", asset!("icons/nixos-symbolic.svg")),
    ("nyarch-symbolic", asset!("icons/nyarch-symbolic.svg")),
    ("ubuntu-symbolic", asset!("icons/ubuntu-symbolic.svg")),
    ("wireguard-symbolic", asset!("icons/wireguard-symbolic.svg")),
];

const MICROPHONE: &[u8] = asset!("icons/micgate.png");
const DEFAULT_WALLPAPER: &[u8] = asset!("images/default_wallpaper.jpg");
pub const DEFAULT_WALLPAPER_SIZE: (i32, i32) = (3840, 2560);
pub const DEFAULT_WALLPAPER_SOURCE_COLOR: u32 = 0x131523;

pub fn default_wallpaper() -> Option<std::path::PathBuf> {
    let directory = gtk4::glib::user_data_dir().join("proscenio");
    let path = directory.join("default_wallpaper.jpg");
    if !path.exists() {
        std::fs::create_dir_all(&directory).ok()?;
        let staging_path = path.with_extension(format!("{}.part", std::process::id()));
        std::fs::write(&staging_path, DEFAULT_WALLPAPER).ok()?;
        std::fs::rename(staging_path, &path).ok()?;
    }
    Some(path)
}

pub fn microphone_icon() -> Option<std::path::PathBuf> {
    let path = crate::core::paths::runtime().join("micgate.png");
    if !path.exists() {
        std::fs::create_dir_all(crate::core::paths::runtime()).ok()?;
        std::fs::write(&path, MICROPHONE).ok()?;
    }
    Some(path)
}

pub fn icon(name: &str) -> Option<&'static [u8]> {
    ICONS
        .iter()
        .find(|(icon, _)| *icon == name)
        .map(|(_, bytes)| *bytes)
}
