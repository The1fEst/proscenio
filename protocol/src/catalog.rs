pub struct Group {
    pub title: &'static str,
    pub features: &'static [Feature],
}

pub struct Feature {
    pub summary: &'static str,
    pub packages: &'static [&'static str],
}

impl Feature {
    const fn new(summary: &'static str, packages: &'static [&'static str]) -> Self {
        Feature { summary, packages }
    }
}

pub const GROUPS: &[Group] = &[
    Group {
        title: "Network",
        features: &[
            Feature::new("Wi-Fi, Ethernet, VPN and the hotspot", &["networkmanager"]),
            Feature::new("Bluetooth and headset media buttons", &["bluez"]),
            Feature::new("Keys for WireGuard connections", &["wireguard-tools"]),
            Feature::new("The firewall", &["ufw"]),
            Feature::new("The Cloudflare WARP toggle", &["cloudflare-warp-bin"]),
        ],
    },
    Group {
        title: "Power",
        features: &[
            Feature::new("The battery indicator and the Power page", &["upower"]),
            Feature::new("The power profile toggle", &["power-profiles-daemon"]),
            Feature::new("Brightness of external monitors", &["ddcutil"]),
            Feature::new("Reboot into… on the session screen", &["efibootmgr"]),
        ],
    },
    Group {
        title: "Sound",
        features: &[
            Feature::new("The audio wave in the media controls", &["cava"]),
            Feature::new("The EasyEffects toggle", &["easyeffects"]),
            Feature::new("The microphone button", &["wireplumber"]),
            Feature::new(
                "The apps sharing the screen or a camera in the privacy section",
                &["pipewire"],
            ),
        ],
    },
    Group {
        title: "Screenshots & Recording",
        features: &[
            Feature::new(
                "Screenshots and the snip actions",
                &["grim", "imagemagick", "wl-clipboard", "satty"],
            ),
            Feature::new("Screen recording", &["slurp", "wf-recorder"]),
            Feature::new("The color picker", &["hyprpicker"]),
        ],
    },
    Group {
        title: "Desktop",
        features: &[
            Feature::new("Blanking, locking and suspending when idle", &["hypridle"]),
            Feature::new("Locking with hyprlock", &["hyprlock"]),
            Feature::new("Unlocking the keyring with the session", &["gnome-keyring"]),
            Feature::new("Colors from JPEG wallpapers", &["libjpeg-turbo"]),
            Feature::new("Video wallpapers", &["mpvpaper", "ffmpeg"]),
            Feature::new(
                "A file picker for wallpapers, pictures and certificates",
                &["kdialog"],
            ),
            Feature::new("The default terminal", &["kitty"]),
        ],
    },
    Group {
        title: "Apps",
        features: &[
            Feature::new("Locating the weather when no city is set", &["geoclue"]),
            Feature::new("Events in the calendar panel", &["evolution-data-server"]),
            Feature::new("Clipboard history in the launcher", &["cliphist"]),
            Feature::new("Math results in the launcher", &["libqalculate"]),
            Feature::new("Flatpak apps in the updates", &["flatpak"]),
        ],
    },
];

pub fn features() -> impl Iterator<Item = &'static Feature> {
    GROUPS.iter().flat_map(|group| group.features)
}

pub fn packages() -> impl Iterator<Item = &'static str> {
    features().flat_map(|feature| feature.packages.iter().copied())
}

pub fn is_listed(package: &str) -> bool {
    packages().any(|listed| listed == package)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_feature_and_package_is_listed_once_under_a_plain_package_name() {
        let summaries: Vec<&str> = features().map(|feature| feature.summary).collect();
        let packages: Vec<&str> = packages().collect();
        for (index, summary) in summaries.iter().enumerate() {
            assert!(!summaries[..index].contains(summary), "{summary}");
        }
        for (index, package) in packages.iter().enumerate() {
            assert!(!packages[..index].contains(package), "{package}");
            assert!(
                package
                    .chars()
                    .all(|character| character.is_ascii_lowercase()
                        || character.is_ascii_digit()
                        || character == '-'),
                "{package}"
            );
        }
        assert!(features().all(|feature| !feature.packages.is_empty()));
        assert!(!is_listed("--overwrite"));
        assert!(!is_listed("linux"));
        assert!(!is_listed(""));
    }
}
