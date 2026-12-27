+++
title = "Global shortcuts"
description = "The global shortcuts proscenio registers with Hyprland through hyprland-global-shortcuts-v1, what each one does, and how to bind them in Hyprland's Lua config or fire them from a script."
+++

At start, proscenio registers its actions with Hyprland through the `hyprland-global-shortcuts-v1`
protocol, under the app ID `proscenio`, and the binds in Hyprland's config decide which keys fire
them. proscenio writes the binds of its own [default keys](#default-keys), the
[workspace keys](@/docs/hyprland.md#workspace-groups) and the [lock keys](@/docs/hyprland.md#lock-keys) into that
config. Hyprland lists what is registered:

```bash
hyprctl globalshortcuts
```

```text
proscenio:oskToggle -> Toggles on screen keyboard on press
proscenio:oskOpen -> Opens on screen keyboard on press
…
```

## Default keys

proscenio binds a key below only while nothing else in Hyprland's config binds it, so a bind of your
own on one of them wins; [Shell keys](@/docs/hyprland.md#shell-keys) tells how it decides. They are bound
after the config's own files, so an `unbind`, `rebind` or `alsobind` there does not reach them.
Change or remove one on the [Keyboard page](@/docs/settings-input.md#keyboard-shortcuts) instead. A shortcut
that lost its only key to a bind of your own is not listed there; a line in
`~/.config/hypr/settings/binds.lua`, below the shell's block, gives it another key:

```lua
shortcut("Shell: Toggle on-screen keyboard", "SUPER + F4", false)
```

The page does not list the binds without a description: held Super, volume up and down, brightness up
and down, and the welcome window. With the bind library of hypr-dots, `unbind("<keys>")` or
`rebind("<keys>", "<keys>")` below the block changes those.

**Shell shortcuts** on the Keyboard page (`keyboard.shellShortcuts`) turns all the default keys off at
once.

| Keys | What they do |
|---|---|
| Ctrl + Escape | `barAndDockToggle`, also while an app inhibits shortcuts |
| Super + Tab | `overviewWorkspacesToggle` |
| Super + A | `searchToggle` |
| Super + V | `overviewClipboardToggle` |
| Super + . | `overviewEmojiToggle` |
| Super + N | `sidebarRightToggle` |
| Super + B | `sidebarLeftToggle` |
| Super + Alt + N | `calendarToggle` |
| Super + M | `mediaControlsToggle` |
| Super + K | `oskToggle` |
| Super + / | `cheatsheetToggle` |
| Ctrl + Alt + Delete | `sessionToggle` |
| Super, held | `workspaceNumber` |
| Print | `regionScreenshot` |
| Super + Shift + R, Super + Alt + R | `regionRecord` |
| Ctrl + Alt + R | Records the screen without sound |
| Super + Shift + Alt + R | Records the screen with sound |
| Super + Ctrl + Shift + R | `recordStop` |
| Ctrl + Super + T | `wallpaperSelectorToggle` |
| Ctrl + Super + Alt + T | `wallpaperSelectorRandom` |
| Ctrl + Super + Shift + D | `toggleLightDark` |
| Volume up, volume down | Changes the volume |
| Mute, Super + Shift + M | Mutes or unmutes the speakers |
| Microphone mute, Alt + / | `micMuteToggle` |
| Next, Super + Shift + N | Next track |
| Previous, Super + Shift + B | Previous track |
| Play, Super + Shift + P | Plays or pauses |
| Brightness up, brightness down | Changes the brightness |
| Super + Space | `xkbLayoutNext` |
| Super + L | Locks the session |
| Super + I | Opens the [settings window](@/docs/settings.md) |
| Shift + Super + Alt + / | Opens the [welcome window](@/docs/first-run.md) |
| Ctrl + Super + R | Restarts the shell |
| Super + G | `gamesToggle`, while games are on |
| Super + Alt + G | `gameMarkToggle`, while games are on |

While the shell is not running, volume and both mutes go through `wpctl`, and Super + Space through
`hyprctl switchxkblayout`.

## Binding a shortcut

In Hyprland's Lua config, the `global` dispatcher fires a shortcut by its full name,
`proscenio:<name>`:

```lua
hl.bind("SUPER + F1", hl.dsp.global("proscenio:volumeMixerToggle"), {
    description = "Shell: Toggle volume mixer",
})
hl.bind("SUPER + F2", hl.dsp.global("proscenio:barToggle"))
```

A bind's `description` is what the [cheatsheet](@/docs/cheatsheet.md) shows for it; the text before the
first colon names the group it is listed under. Binds without a description stay out of the
cheatsheet.

A shortcut that acts on a panel acts on the monitor Hyprland reports as focused, or on the first
monitor when there is none.

### Press and release

Hyprland tells proscenio when a bound key goes down, and a bind with `release = true` tells it when
the key comes up. Only `workspaceNumber` uses the release, so it takes two binds per key:

```lua
hl.bind("Menu", hl.dsp.global("proscenio:workspaceNumber"), {
    ignore_mods = true,
    transparent = true,
})
hl.bind("Menu", hl.dsp.global("proscenio:workspaceNumber"), {
    ignore_mods = true,
    transparent = true,
    release = true,
})
```

While the key is held, the workspace indicator shows numbers instead of app icons, and a bar set to
hide itself shows up.

### From a script

`hyprctl dispatch` fires a shortcut from anywhere, with the same `hl.dsp` expression a bind uses. In
`~/.config/hypr/hypridle.conf`, for instance:

```ini
general {
    lock_cmd = hyprctl dispatch 'hl.dsp.global("proscenio:lock")'
    after_sleep_cmd = hyprctl dispatch 'hl.dsp.global("proscenio:lockFocus")'
}
```

## The shortcuts

### Panels

| Name | Does |
|---|---|
| `barToggle`, `barOpen`, `barClose` | Shows or hides the [bar](@/docs/bar.md) on every monitor |
| `barAndDockToggle` | [Shows the bar and the dock](@/docs/dock.md#showing-the-bar-and-the-dock) of the focused monitor over everything, or hides them again |
| `sidebarRightToggle`, `sidebarRightOpen`, `sidebarRightClose` | The [sidebar](@/docs/sidebar.md) |
| `calendarToggle` | The [calendar](@/docs/calendar.md), at the bar's clock |
| `sidebarLeftToggle` | The [left sidebar](@/docs/sidebar-left.md) |
| `sessionToggle`, `sessionOpen`, `sessionClose` | The [session screen](@/docs/session-screen.md) |
| `mediaControlsToggle`, `mediaControlsOpen`, `mediaControlsClose` | The [media controls](@/docs/media-controls.md) |
| `volumeMixerToggle`, `volumeMixerOpen`, `volumeMixerClose` | The [volume mixer](@/docs/volume-mixer.md) |
| `cheatsheetToggle`, `cheatsheetOpen`, `cheatsheetClose` | The [cheatsheet](@/docs/cheatsheet.md) |
| `oskToggle`, `oskOpen`, `oskClose` | The [on-screen keyboard](@/docs/on-screen-keyboard.md) |
| `osdVolumeTrigger` | Shows the on-screen [indicator](@/docs/osd.md) for its timeout |
| `osdVolumeHide` | Hides it |

### Overview and launcher

| Name | Does |
|---|---|
| `searchToggle` | The [overview](@/docs/overview.md) with its launcher |
| `overviewWorkspacesToggle` | The same as `searchToggle` |
| `overviewWorkspacesClose` | Closes the overview |
| `overviewClipboardToggle` | The overview with the clipboard prefix typed in |
| `overviewEmojiToggle` | The overview with the emoji prefix typed in |

### Screenshots and recording

| Name | Does |
|---|---|
| `regionScreenshot` | The [region selector](@/docs/region-selector.md), to take a screenshot |
| `regionRecord` | The region selector, to record without sound |
| `regionRecordWithSound` | The region selector, to record with sound |
| `recordStop` | Stops the running recording |
| `scrollFinish` | Finishes the running [scrolling capture](@/docs/region-selector.md#scrolling-capture) |
| `scrollCancel` | Cancels the running scrolling capture |

### Wallpaper

| Name | Does |
|---|---|
| `wallpaperSelectorToggle` | The [wallpaper selector](@/docs/wallpaper-selector.md) |
| `wallpaperSelectorRandom` | Applies a random wallpaper from the selector's folder |

### Games

| Name | Does |
|---|---|
| `gamesToggle` | Hides the special workspace of the focused game; otherwise shows the running game, or opens the [game picker](@/docs/workspaces.md#switching-to-a-game) when several run; with none, opens the [games settings](@/docs/settings-apps.md#games) unless games go to their own workspace |
| `gameMarkToggle` | Marks the focused window as a game: its class joins **Treat as a game** and the window moves to the games workspace, shown even when games open in the background. On a game, removes its class from the list (into **Do not treat as a game** when the built-in rules or the Steam recognition would add it again) and returns the window to the workspace shown on its monitor. With games off or without their own workspace, opens the [games settings](@/docs/settings-apps.md#games). Does nothing without a focused window, for the shell's own windows or while the session is locked |

### Session and input

| Name | Does |
|---|---|
| `lock` | Locks the session with the [lock screen](@/docs/lock.md) |
| `lockFocus` | Gives the lock screen the keyboard again, for after resuming |
| `workspaceNumber` | Shows workspace numbers while held |
| `micMuteToggle` | Mutes or unmutes the default microphone |
| `xkbLayoutNext` | Switches every keyboard to the next layout |
| `toggleLightDark` | Switches the palette between light and dark mode |

`micMuteToggle` exists when the shell reached the sound server at start. Whenever the default
microphone is muted or unmuted, from this shortcut or anywhere else, the [on-screen
display](@/docs/osd.md) says so, or a short-lived notification does when `osd.microphone` is off, and
with `sounds.microphone` on, the default, the sound theme's `device-removed` or `device-added`
plays.

## Shortcuts and IPC

Most shortcuts have a twin among the [IPC](@/docs/ipc.md) functions. `workspaceNumber`, `micMuteToggle`,
`xkbLayoutNext`, `recordStop` and `barAndDockToggle` exist only as shortcuts; the settings window, the media players and
brightness only through IPC, so a key reaches them with `hl.dsp.exec_cmd`:

```lua
hl.bind("SUPER + F3", hl.dsp.exec_cmd("proscenio ipc call mpris playPause"), {
    locked = true,
})
```

Buttons inside the shell that stand for a shortcut run the same action without going through
Hyprland: the bar's games cell, screen snip and keyboard buttons, the screenshot and on-screen
keyboard [quick toggles](@/docs/quick-toggles.md), the dock's overview button, the launcher's `/wallpaper`
action and the welcome window's keybinds button.

## Registration

Each action is registered once, with its name as the shortcut ID, its description, and an empty
trigger description; Hyprland passes the pressed and released events back on the same Wayland
connection. An app ID and shortcut ID pair can be registered only once per compositor; a second
registration of the same pair is the protocol error `already_taken`.
