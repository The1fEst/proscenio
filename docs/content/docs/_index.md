+++
title = "Overview"
description = "proscenio is a desktop shell for Hyprland, written in Rust with GTK 4, that draws the bar, the panels, the lock screen and a settings app in one process."
+++

proscenio is a desktop shell for Hyprland, written in Rust with GTK 4. It draws everything around
the windows: the bar, the sidebar with its quick toggles, notifications, the dock, the launcher and
workspace overview, on-screen indicators, the session and lock screens, and a settings app for the
shell and for Hyprland itself. Its colors come from the wallpaper.

![The desktop with the sidebar open, in dark mode](/img/screenshots/sidebar-dark.webp)

It is built to stay small and quick:

- every panel is compiled Rust, with no scripting engine underneath;
- GTK's Cairo renderer is the default, so the shell's surfaces hold no GPU memory;
- a hidden panel gives back its surface and buffers instead of waiting off screen.

*Proscenio* is Italian for the proscenium, the front of the stage before the curtain.

## Built on Hyprland

proscenio runs only on Hyprland, and leans on it in three places:

- the IPC sockets `.socket.sock` and `.socket2.sock` under `$HYPRLAND_INSTANCE_SIGNATURE`, for
  workspaces, windows, monitors, the keyboard layout and every dispatch (`hl.dsp.*`);
- Hyprland's Wayland protocols: `hyprland-global-shortcuts-v1` for keybinds,
  `hyprland-focus-grab-v1` for closing panels on an outside click, `hyprland-toplevel-export-v1`
  for window previews, and `hyprland-lock-notify-v1` for the session's lock state;
- Hyprland's Lua config, which the settings window writes and reads back with `getoption`.

[Hyprland integration](@/docs/hyprland.md) has the details.

## Start here

| Page | What it covers |
|---|---|
| [Building and installing](@/docs/installing.md) | What proscenio needs, where it goes, how to start it, and the programs each feature calls |
| [First run](@/docs/first-run.md) | What the first start sets up and the welcome window |
| [Files and folders](@/docs/files.md) | Every file proscenio reads or writes |
| [Switching to oo7](@/docs/switching-to-oo7.md) | Replacing GNOME Keyring with oo7, and going back |
| [Command line](@/docs/command-line.md) | The subcommands of the `proscenio` binary |

## The shell

| Page | What it covers |
|---|---|
| [The bar](@/docs/bar.md) | The bar on each screen and every group, indicator and popup in it |
| [Workspaces](@/docs/workspaces.md) | The workspace indicator in the bar |
| [System tray](@/docs/tray.md) | Tray icons, the overflow menu and item menus |
| [The sidebar](@/docs/sidebar.md) | The panel on the right edge: system buttons, sliders, notification list |
| [Quick toggles](@/docs/quick-toggles.md) | The toggle grid, edit mode and the dialogs the tiles open |
| [Notifications](@/docs/notifications.md) | The notification server, popups, history, Do Not Disturb and quiet screen sharing |
| [The dock](@/docs/dock.md) | Pinned and running apps with live window previews |
| [Overview and launcher](@/docs/overview.md) | Search, math, commands, clipboard and emoji, over a grid of workspaces |
| [The background](@/docs/background.md) | The wallpaper, its parallax, and the clock and weather over it |
| [Screen corners](@/docs/screen-corners.md) | Rounded corners and the corner regions that open panels |
| [Title bars](@/docs/title-bars.md) | The Hyprland plugin that draws title bars on floating windows that ask for one |
| [Calendar](@/docs/calendar.md) | The month view, the pomodoro timer and stopwatch |
| [Left sidebar](@/docs/sidebar-left.md) | The panel on the left edge with quick notes in tabs, saved by themselves, and what is using the microphone, screen or camera |
| [Media controls](@/docs/media-controls.md) | Player cards colored from the album art |
| [Volume mixer](@/docs/volume-mixer.md) | The output device, the master volume and the volume of each app playing sound |
| [On-screen display](@/docs/osd.md) | The volume, brightness and gamma indicator |
| [On-screen keyboard](@/docs/on-screen-keyboard.md) | The keyboard that types through `mayido` |
| [Cheatsheet](@/docs/cheatsheet.md) | Every Hyprland keybind, grouped |
| [Screenshots and recording](@/docs/region-selector.md) | The region selector and screen recording |
| [Wallpaper selector](@/docs/wallpaper-selector.md) | The folder browser that picks a wallpaper |
| [Session screen](@/docs/session-screen.md) | The power menu |
| [Lock screen](@/docs/lock.md) | The session lock, PAM and fingerprint unlocking |

## Settings

| Page | What it covers |
|---|---|
| [The settings window](@/docs/settings.md) | Layout, search, how controls behave and where values are stored |
| [Network settings](@/docs/settings-network.md) | Wi-Fi, connections, the hotspot, proxy and firewall |
| [Bluetooth and devices](@/docs/settings-devices.md) | Pairing devices and turning input devices on or off |
| [Display settings](@/docs/settings-displays.md) | Monitor layout, modes, color, HDR and night light |
| [Sound settings](@/docs/settings-sound.md) | Devices, volume levels per app and card profiles |
| [Power and screen lock](@/docs/settings-power.md) | Idle timeouts, buttons and lid, battery, power profiles, the lock |
| [Multitasking settings](@/docs/settings-multitasking.md) | Layouts, gaps, focus, workspaces, the overview and swiping |
| [Appearance settings](@/docs/settings-appearance.md) | Colors, fonts, windows, the background, the bar and the panels |
| [Apps settings](@/docs/settings-apps.md) | Default apps, file types and window rules |
| [Mouse, keyboard and accessibility](@/docs/settings-input.md) | Pointer, touchpad and gestures, keyboard and shortcuts, accessibility |
| [System settings](@/docs/settings-system.md) | Notifications, privacy, language, date and time, users, services |

## Look and feel

| Page | What it covers |
|---|---|
| [Colors from the wallpaper](@/docs/colors.md) | `proscenio switchwall`, the generated palette and app color files |
| [Design system](@/docs/design.md) | The palette roles, transparency, rounding, fonts, motion and widgets |

## Integration

| Page | What it covers |
|---|---|
| [Global shortcuts](@/docs/shortcuts.md) | Every shortcut name and how to bind it in Hyprland |
| [IPC](@/docs/ipc.md) | Calling the running shell from scripts |
| [Polkit agent](@/docs/polkit.md) | The authentication dialog for polkit |
| [Keyring prompt](@/docs/keyring-prompt.md) | The password prompt for GNOME Keyring, oo7 and other gcr prompter clients |

## Internals

| Page | What it covers |
|---|---|
| [Architecture](@/docs/architecture.md) | How the process is organized and the mechanisms the panels share |
| [Hyprland integration](@/docs/hyprland.md) | The sockets, protocols and config files proscenio works through |
