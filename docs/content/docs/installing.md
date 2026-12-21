+++
title = "Building and installing"
description = "What proscenio needs to build and run, where the binary and the polkit policy go, how to start it with a Hyprland session, and the programs each feature calls."
+++

proscenio is the shell binary, a package helper, `proscenio-packages`, and the PAM module and helper
of the [encrypted home](@/docs/encrypted-home.md). It needs Hyprland to run, a few libraries to build, and,
for some features, programs it calls on demand.

## Building

| Needed to build | Version |
|---|---|
| Rust | edition 2024, so Rust 1.85 or newer |
| GTK | 4.22 or newer |
| gtk4-layer-shell | 1.3 or newer |
| libpulse | the PulseAudio client library; a PipeWire session serves it through `pipewire-pulse` |
| libwayland-client | loaded when the shell starts, not linked |
| libpam | linked by the shell and the PAM module |
| libalpm | from pacman; linked by `proscenio-packages` only, so the shell starts whatever libalpm is installed |

```bash
cargo build --release --workspace
```

The binaries land in `target/release/` as `proscenio`, `proscenio-packages` and
`proscenio-encrypted-home`, and the PAM module as `libpam_proscenio_home.so`. The workspace member
`protocol` holds the messages the first two exchange. The release profile links with LTO into a single
codegen unit, aborts on panic and strips symbols. `cargo build --profile profiling` builds the same
code with line tables kept, for a profiler.

## Installing

On Arch Linux, `packaging/PKGBUILD` builds the package `fEst-proscenio` from `main` on GitHub; it
installs the binaries, the PAM module with its systemd drop-in, the polkit policy and, in
`/usr/share/proscenio/greeter`, the files of the [login screen](@/docs/login-screen.md#setting-it-up). It depends on `hyprland`, which the shell talks to; on `adw-gtk-theme-git`, `darkly-bin`, `papirus-icon-theme`
and `bibata-cursor-theme-bin`, the themes the first-launch defaults apply; and on `hyprpm`, `git`,
`gcc`, `make` and `pkgconf`, which build the [title bars](@/docs/title-bars.md#installing) plugin:

```bash
curl -fsSLO https://raw.githubusercontent.com/The1fEst/proscenio/main/packaging/PKGBUILD
makepkg -si
```

The shell's own update runs the same two steps in `~/.cache/proscenio/package` (see
[Updates](@/docs/settings-system.md#updates)). From the Arch Linux ISO, the [Arch Linux installer](@/docs/installer.md)
installs Arch Linux with the shell. Elsewhere, install the build by hand:

```bash
sudo install -m755 target/release/proscenio /usr/bin/proscenio
sudo install -Dm755 target/release/proscenio-packages /usr/lib/proscenio/proscenio-packages
sudo install -m644 packaging/dev.fEst.Proscenio.policy /usr/share/polkit-1/actions/
```

For an [encrypted home](@/docs/encrypted-home.md), also install its module, helper, drop-in and unit:

```bash
sudo install -Dm755 target/release/libpam_proscenio_home.so /usr/lib/security/pam_proscenio_home.so
sudo install -Dm755 target/release/proscenio-encrypted-home /usr/lib/proscenio/proscenio-encrypted-home
sudo install -Dm644 packaging/user-runtime-dir-encrypted-home.conf \
  /usr/lib/systemd/system/user-runtime-dir@.service.d/proscenio-encrypted-home.conf
sudo install -Dm644 -t /usr/lib/systemd/system packaging/proscenio-encrypted-home-logout@.service
sudo systemctl daemon-reload
```

The policy defines the polkit action `dev.fEst.Proscenio.system`, which names `/usr/bin/proscenio` as
its program. The settings that change the system run that binary as root through `pkexec`: the
firewall rules, the power button and lid actions, the battery charge limit and the system language.
With the policy installed, an active session authenticates once and the authorization is kept for
five minutes, so several changes in a row ask once. Without it, or with the binary somewhere else,
`pkexec` asks every time. Four more actions name `/usr/lib/proscenio/proscenio-packages` and tell
its modes apart by the first argument, and all ask every time: `dev.fEst.Proscenio.packages` for
`session`, which a system update runs as root; `dev.fEst.Proscenio.install` for `install`, which
installs the packages of [optional features](@/docs/settings-system.md#optional-features) from the
repositories; `dev.fEst.Proscenio.install-session` for `install-session`, the same root session as
`session`, which installs their AUR packages; and `dev.fEst.Proscenio.hyprpm` for `hyprpm`, which
[installs, updates and rebuilds the title bars](@/docs/title-bars.md#the-root-session). The mode
`set-up <user> <package>…`, which the [installer](@/docs/installer.md#the-desktop) runs as root in the new
system, has no action: it sets up the optional features of those packages for that user, as `install`
does after installing, writes plain text and loads no kernel module. Through `pkexec` it falls under
polkit's `org.freedesktop.policykit.exec`, which asks for an administrator's password every time.

{% <admonition kind="note"> %}

A shell started by a systemd user unit inherits systemd's `PATH`, not the one your login shell
builds. The programs proscenio runs have to be found there, which `/usr/bin` always is and
`~/.cargo/bin` or `~/.local/bin` usually are not.

{% </admonition> %}

## Starting it

Run one proscenio per Hyprland session. It takes over these roles on the session bus, so another
program holding one of them has to go:

| Role | Bus name or registration |
|---|---|
| Notification server | `org.freedesktop.Notifications` |
| Tray host | `org.kde.StatusNotifierWatcher` |
| Polkit authentication agent | registered with `org.freedesktop.PolicyKit1` for the session |
| Keyring prompter | `org.gnome.keyring.SystemPrompter` |

The package installs the user unit `proscenio.service`, which Hyprland's `hyprland-session.target`
starts in every session of a non-system user; the login screen's own Hyprland runs as the system
user `greeter` and does not start it. The unit restarts the shell if it ever exits:

```ini
[Unit]
Description=proscenio
PartOf=graphical-session.target
After=graphical-session.target
ConditionUser=!@system
StartLimitIntervalSec=300
StartLimitBurst=20

[Service]
Type=notify
ExecStart=/usr/bin/proscenio
Restart=on-failure
RestartSec=2
Slice=session.slice
KillMode=process

[Install]
WantedBy=hyprland-session.target
```

The package links the unit into `hyprland-session.target.wants`, so `systemctl --user disable
proscenio.service` does not stop it from starting. `systemctl --user mask proscenio.service` does;
`systemctl --user unmask proscenio.service` undoes it.

With `Type=notify`, systemd treats the unit as started when proscenio sends `READY=1` to the socket
in `NOTIFY_SOCKET`. It does so once the session bus shows the notification server name, the
`org.kde.StatusNotifierWatcher` name and the bar's `org.kde.StatusNotifierHost-<pid>` name, all
owned by proscenio, so units ordered `After=` it can rely on the tray and the notification server.
If a name is still not owned by proscenio after 10 seconds, for example because another notification
daemon holds it, proscenio writes a line naming the process that holds it to its log and sends
`READY=1` anyway. Without `NOTIFY_SOCKET`, as under `Type=simple` or when started by hand, nothing
is sent.

## Hyprland's config {#hyprlands-config}

The settings window writes Hyprland options, monitor rules, window rules and shortcuts to one file
per area under `~/.config/hypr/settings/`, in Hyprland's Lua syntax: `appearance.lua`,
`displays.lua`, `keyboard.lua` and so on. Hyprland applies them only if its config loads that
folder, and loads it last, so that a change made in the settings window wins over the rest of the
config.

When the shell starts and `~/.config/hypr/hyprland.lua` has no line outside a comment that requires
`"settings." ..` some name, the shell adds this block at the end of the file and reloads Hyprland:

```lua
-- What the proscenio settings app writes, over everything above --
do
    local config_dir = package.path:match("^(.-)/%?%.lua")
    local listing = config_dir and io.popen("ls -1 '" .. (config_dir:gsub("'", "'\\''")) .. "/settings' 2>/dev/null")
    if listing then
        for name in listing:lines() do
            local area = name:match("^(.+)%.lua$")
            if area then
                require("settings." .. area)
            end
        end
        listing:close()
    end
end
```

Hyprland puts the folder of its main config first in `package.path`, so the block finds
`settings/` next to `hyprland.lua`. A config with no `hyprland.lua`, such as one in
`hyprland.conf`, is left as it is.

When `hyprland.lua` is missing and `hyprland.conf` is not there, or `hyprland.lua` is exactly the file Hyprland generates on its first start, the
shell writes this file instead, and reloads Hyprland:

```lua
dofile("/usr/share/proscenio/hyprland/defaults.lua")

-- What the proscenio settings app writes, over everything above --
…
```

The generated file is the one that starts with the `AUTOGENERATED HYPRLAND CONFIG` header and the
`hl.config({ autogenerated = true })` line, followed by `/usr/share/hypr/hyprland.lua`, with or
without the block above at its end. Without that line Hyprland shows no warning about an
autogenerated config and does not start `hyprland-welcome`. A file that differs in any way keeps the
block-only behavior above, so a config of your own or of a dotfiles repository gets none of the
defaults.

The shell does this only while `defaults.lua` and `bindlibrary.lua` are both installed.

The [default config](@/docs/hyprland.md#default-config) is `defaults.lua` in the package, and it loads
`shell.lua`, the shell's own [layer rules and binds](@/docs/hyprland.md#shell-rules-and-binds). A config of
your own loads `shell.lua` itself.

`binds.lua` also holds the Super + number, Super + Alt + number and Ctrl + Super + arrow binds of the
[workspace groups](@/docs/hyprland.md#workspace-groups), so the config binds none of those keys, the
Caps Lock and Num Lock binds of the [on-screen display](@/docs/hyprland.md#lock-keys), and the
[default keys](@/docs/shortcuts.md#default-keys) of the shell's own features, which give way to any bind the
config has on the same key. The changed-shortcut lines in that file call a `shortcut` function that the config has to define.

The [login screen](@/docs/login-screen.md#setting-it-up) has a Hyprland config of its own, which the
package installs and no session loads.

Idle timeouts go to `~/.config/hypr/hypridle.conf`, the file `hypridle` reads.

The title bars on floating windows come from a separate Hyprland plugin, which `hyprpm` installs;
see [Title bars](@/docs/title-bars.md#installing).

## Fonts

Every icon in the shell is a glyph of **Material Symbols Rounded**, so that font is required. The
text fonts are settings, and these are the defaults:

| Role | Default |
|---|---|
| Main, titles and reading | Google Sans |
| Reading | Google Sans |
| Expressive | Space Grotesk |
| Monospace and Nerd icons | JetBrains Mono NF |

The package installs Google Sans and Google Sans Flex, the clock's digital font, into
`/usr/share/fonts/proscenio`, and depends on `ttf-material-symbols-variable-git`,
`otf-space-grotesk` and `ttf-jetbrains-mono-nerd`.

## Services on the system bus

The pages and panels that need one of these say so when it is missing, and the rest of the shell
works without it.

| Service | What needs it |
|---|---|
| NetworkManager | Wi-Fi, Ethernet, VPN, the hotspot and the network indicators |
| BlueZ | Bluetooth and headset media buttons |
| UPower | the battery indicator and the power page |
| power-profiles-daemon | the power profile toggle |
| AccountsService | the Users page |
| GeoClue | locating the weather when no city is set; the forecast itself comes from wttr.in |

## Services on the session bus

Both are optional.

| Service | What needs it |
|---|---|
| Evolution Data Server (`evolution-data-server`) | the events in the [calendar panel](@/docs/calendar.md) and the [Calendars](@/docs/settings-system.md#calendars) settings, where the shell selects, adds and removes the calendars; without it they do not appear |
| Secret Service (`org.freedesktop.secrets`), such as GNOME Keyring (`gnome-keyring`) or oo7 (`oo7`) | [encrypting](@/docs/files.md#encryption) the shell's personal files, which are plain without it, and [unlocking the keyring](@/docs/lock.md#the-keyring) with the session |

Only one program can own `org.freedesktop.secrets`. GNOME Keyring needs no setup.
[System › Optional features](@/docs/settings-system.md#optional-features) offers oo7 when no other program
serves the name, or GNOME Keyring does, and switches from GNOME Keyring to it.
[Switching to oo7](@/docs/switching-to-oo7.md) describes the same switch by hand, and how to replace another
keyring. After installing oo7 by hand, enable the service, which then serves from the next login:

```bash
systemctl --user enable oo7-daemon
```

## Programs called on demand

proscenio runs these when a feature needs them. A missing one disables only that feature, and the
settings page it belongs to names it along with the package it comes in.
[System › Optional features](@/docs/settings-system.md#optional-features) lists these features and the
services above with their packages, and installs the missing ones. It leaves out `libpulse` and
`accountsservice`, which the package depends on; `mayido`, which neither the repositories nor the
AUR carry; and `paru` and `yay`.

| Program | Arch package | Without it |
|---|---|---|
| `cava` | cava | the media controls show no audio wave |
| `ddcutil` | ddcutil | external monitors' brightness cannot change |
| `djpeg` | libjpeg-turbo | the shell cannot read colors from a JPEG wallpaper |
| `easyeffects` | easyeffects | the EasyEffects toggle does nothing |
| `efibootmgr` | efibootmgr | the session screen has no **Reboot into…** button |
| `flatpak` | flatpak | the update count leaves out Flatpak apps, and the Flatpak setting and lists do not appear |
| `grim`, `magick`, `wl-copy`, `satty` | grim, imagemagick, wl-clipboard, satty | screenshots and the snip actions fail |
| `hypridle` | hypridle | the session never blanks, locks or suspends on its own |
| `hyprlock` | hyprlock | the session always locks with proscenio's own lock screen |
| `hyprpicker` | hyprpicker | the color picker does nothing |
| `kdialog` | kdialog | there is no file picker for wallpapers, pictures and certificates |
| `kitty` | kitty | the default terminal command opens nothing |
| `mpvpaper`, `ffmpeg` | mpvpaper, ffmpeg | a video cannot be the wallpaper |
| `nmcli` | networkmanager | VPN files cannot be imported |
| `pactl` | libpulse | `proscenio record --sound` finds no output to record |
| `paplay` | libpulse | alert sounds, notification sounds included, stay silent |
| `paru` or `yay` | paru or yay (AUR) | the update count leaves out AUR packages, since `pacman` counts the repositories only |
| `pw-dump` | pipewire | the left sidebar's privacy section does not name the apps that share the screen or use a camera through PipeWire |
| `qalc` | libqalculate | the launcher shows no math results |
| `slurp`, `wf-recorder` | slurp, wf-recorder | screen recording fails |
| `ufw` | ufw | the firewall cannot be set up |
| `warp-cli` | cloudflare-warp-bin (AUR) | the Cloudflare WARP toggle stays unavailable |
| `wg` | wireguard-tools | a WireGuard connection gets no key |
| `wpctl` | wireplumber | the microphone button does nothing |
| `mayido` | none in the repositories or the AUR | the on-screen keyboard types nothing |

## Renderer

The shell draws with GTK's Cairo renderer by default, so its surfaces hold no GPU memory. OpenGL and
Vulkan are a setting away. A newly picked renderer is on trial: after the restart a dialog, drawn
with Cairo so that it shows even if the new renderer fails, asks whether to keep it, and reverting,
closing it or letting its 15 seconds run out goes back to the previous one. `GSK_RENDERER` set in
the environment overrides the setting and stays in the environment the shell's apps inherit; a
renderer the shell picks from the setting is cleared once its windows exist, so the apps it starts
do not inherit that one.
