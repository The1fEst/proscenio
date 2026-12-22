+++
title = "IPC"
description = "Calling the running shell from scripts with proscenio ipc, the D-Bus interface behind it, and every target and function it answers."
+++

Scripts, key binds and other programs reach the running shell through `proscenio ipc`:

```bash
proscenio ipc show
proscenio ipc call <target> <function> [arguments…]
```

`show` lists every target and its functions. `call` runs one function, with exactly as many arguments
as it takes:

```bash
proscenio ipc call sidebarRight toggle
proscenio ipc call settings openPage sound
proscenio ipc call wallpapers apply ~/Pictures/Wallpapers/dunes.jpg
```

The client starts no GTK and builds no window: it makes one D-Bus call to the shell, prints the reply
and exits. It waits at most five seconds.

## Output and exit status

| Exit status | When |
|---|---|
| 0 | The shell answered, even if it answered with an error |
| 1 | The command line is not `show` or `call …`; the usage goes to stderr |
| 255 | No shell answered; `No running instance of proscenio.` goes to stderr |

`proscenio ipc show >/dev/null` is therefore a cheap test for a running shell. Every function returns
nothing, so a successful `call` prints nothing. A call the shell cannot run prints one of these on
stderr and still exits with 0:

| Message | Cause |
|---|---|
| `Target required to send message.` | `call` with no target |
| `Function required to send message.` | A target with no function |
| `Target not found.` | No such target |
| `Function not found.` | No such function on that target |
| `Too few arguments provided (1 required but 0 were provided.)` | Fewer arguments than the function takes; a second line gives the function's definition |
| `Too many arguments provided (…)` | More arguments than the function takes, with the same second line |

`show` prints each target as `target <name>` and each of its functions, indented, as
`function <name>(<parameters>): void`:

```text
target settings
  function open(): void
  function openPage(page: string): void
  function close(): void
  function toggle(): void
```

## The D-Bus interface

The shell exports the interface on the session bus, under its application ID:

| Part | Name |
|---|---|
| Bus name | `dev.fEst.Proscenio` |
| Object path | `/dev/fEst/Proscenio` |
| Interface | `dev.fEst.Proscenio.Ipc` |

| Method | Signature | Returns |
|---|---|---|
| `Show` | `() → (s targets)` | The text `ipc show` prints |
| `Call` | `(as arguments) → (s output, s error)` | `arguments` is what follows `call` on the command line; `error` is one of the messages above, or empty |
| `Dmenu` | `(s prompt, s placeholder, u lines, b promptOnly, as items) → (b accepted, s choice)` | Opens the launcher on the focused monitor with `items` and replies when it closes; `accepted` is false when it was cancelled. The reply waits as long as the launcher is open, so the call needs no timeout. [`proscenio dmenu`](@/docs/command-line.md#dmenu) makes it |

Any D-Bus client can call it:

```bash
gdbus call --session --dest dev.fEst.Proscenio --object-path /dev/fEst/Proscenio \
    --method dev.fEst.Proscenio.Ipc.Call "['settings', 'openPage', 'sound']"
```

The `proscenio ipc` client calls without auto-start, so it never starts a shell.

## Targets

Functions of panels that exist on every monitor act on the monitor Hyprland reports as focused, or
the first monitor when there is none.

| Target | Function | Effect |
|---|---|---|
| `bar` | `toggle`, `open`, `close` | Shows or hides the [bar](@/docs/bar.md) on every monitor |
| `sidebarRight` | `toggle`, `open`, `close` | The [sidebar](@/docs/sidebar.md) |
| `session` | `toggle`, `open`, `close` | The [session screen](@/docs/session-screen.md) |
| `sidebarLeft` | `toggle`, `open`, `close` | The [left sidebar](@/docs/sidebar-left.md) |
| `calendar` | `toggle`, `open`, `close` | The [calendar](@/docs/calendar.md), opened at the bar's clock |
| `cheatsheet` | `toggle`, `open`, `close` | The [cheatsheet](@/docs/cheatsheet.md) |
| `mediaControls` | `toggle`, `open`, `close` | The [media controls](@/docs/media-controls.md) |
| `volumeMixer` | `toggle`, `open`, `close` | The [volume mixer](@/docs/volume-mixer.md), when a sound server was running as the shell started |
| `search` | `toggle`, `open`, `close` | The [overview](@/docs/overview.md) with its launcher |
| | `workspacesToggle`, `workspacesClose` | The same as `toggle` and `close` |
| | `clipboardToggle` | Toggles the overview with the clipboard prefix typed in |
| | `emojiToggle` | Toggles the overview with the emoji prefix typed in |
| `osdVolume` | `trigger` | Shows the on-screen [indicator](@/docs/osd.md), volume unless another one was shown last, for `osd.timeout` milliseconds, 1000 by default |
| | `toggle` | Shows the indicator until the next `toggle`, or hides it |
| | `hide` | Hides it |
| `region` | `screenshot`, `record`, `recordWithSound` | Opens the [region selector](@/docs/region-selector.md) to take a screenshot or record, with or without sound |
| | `stopRecording` | Stops the running recording, as `recordStop` does in [Global shortcuts](@/docs/shortcuts.md); nothing happens with no recording |
| | `finishScroll`, `cancelScroll` | Finishes or cancels the running [scrolling capture](@/docs/region-selector.md#scrolling-capture); nothing happens with none |
| `mpris` | `playPause`, `previous`, `next` | The active player: the one playing most recently, else the first. `next` seeks to the end of the track when the player cannot skip but can seek |
| | `pauseAll` | Pauses every player that can pause |
| `brightness` | `increment`, `decrement` | The focused monitor's brightness, in steps of 5 %. At zero, `decrement` dims further through the gamma of the screen's color matrix, down to 25 %, and `increment` brings the gamma back to 100 % before it raises the brightness |
| | `set(percent: string)` | Sets the focused monitor's brightness to that percent, leaving the gamma alone; a value that is not a whole number from 0 to 100 is ignored |
| `audio` | `cycleOutput` | Makes the next available output (sink) the default, in the order of the sink names, and wraps after the last. A sink whose ports are all unavailable is skipped. Nothing happens with no other available sink, or when no sound server was running as the shell started. It sets the default sink exactly as the device list in [Sound settings](@/docs/settings-sound.md) does |
| | `increment`, `decrement` | The default output's volume, in steps of 2 %, or 1 % below 10 %. `increment` stops at 100 % |
| | `incrementFocused`, `decrementFocused` | The volume of the focused window's app, in the same steps and with the same limits as a [scroll over its dock button](@/docs/dock.md#volume), whether or not the dock is enabled. The [on-screen display](@/docs/osd.md) shows the result. Nothing happens without a focused window |
| | `setVolume(percent: string)` | Sets that volume to that percent; a value that is not a whole number from 0 to 100 is ignored |
| | `toggleMute` | Mutes or unmutes the default output |
| | `toggleMicrophoneMute` | Mutes or unmutes the default microphone, as `micMuteToggle` does in [Global shortcuts](@/docs/shortcuts.md) |
| `keyboard` | `cycleLayout` | Switches every keyboard to the next layout, as `xkbLayoutNext` does in [Global shortcuts](@/docs/shortcuts.md); nothing happens with one layout |
| `theme` | `toggleLightDark` | Switches between dark and light mode with `proscenio switchwall --noswitch`; see [Colors from the wallpaper](@/docs/colors.md) |
| | `setDarkMode`, `setLightMode` | Switches to dark or light mode the same way, instead of toggling |
| `games` | `toggle` | Hides the special workspace of the focused game; otherwise shows the running game, or toggles the [game picker](@/docs/workspaces.md#switching-to-a-game) when several run; with none, opens the [games settings](@/docs/settings-apps.md#games) unless games go to their own workspace |
| | `toggleMark` | The same as the `gameMarkToggle` [shortcut](@/docs/shortcuts.md#games) |
| `wallpaperSelector` | `toggle` | The [wallpaper selector](@/docs/wallpaper-selector.md) |
| | `random` | Applies a random wallpaper from the selector's folder; with a [wallpaper per monitor](@/docs/background.md#a-wallpaper-per-monitor), to the focused monitor |
| | `next` | Changes the wallpaper to the next picture of the selector's folder, in the [slideshow](@/docs/background.md#slideshow)'s order |
| `wallpapers` | `apply(path: string)` | Sets `path` as the wallpaper of every monitor and recolors, keeping the mode |
| `settings` | `toggle`, `open`, `close` | The [settings](@/docs/settings.md) window |
| | `openPage(page: string)` | Opens the settings at a page |
| `osk` | `toggle`, `open`, `close` | The [on-screen keyboard](@/docs/on-screen-keyboard.md) |
| `lock` | `activate` | Locks the session with the [lock screen](@/docs/lock.md), or with `hyprlock` when `lock.useHyprlock` is on and it is installed |
| | `focus` | Gives the lock screen the keyboard again, for after resuming |
| `inhibit` | `toggle`, `enable`, `disable` | The idle and sleep inhibitor of the [Keep awake](@/docs/quick-toggles.md#keep-awake) toggle; `enable` holds it until it is released |
| | `enableFor(minutes: string)` | Holds it for that many minutes; a value that is not a whole number above 0 is ignored |
| `nightLight` | `toggle`, `enable`, `disable` | The [Night Light](@/docs/quick-toggles.md#night-light) toggle, which also overrides its schedule until the schedule next moves away from or arrives at the new state |
| | `setTemperature(kelvin: string)` | Saves `light.night.colorTemperature`; a value that is not a whole number from 1000 to 6500 is ignored |
| `powerProfile` | `cycle` | Moves to the next profile, as the [Power Profile](@/docs/quick-toggles.md#power-profile) toggle does |
| `terminal` | `open` | Starts the terminal of [**Terminal**](@/docs/settings-apps.md#terminal) |
| `welcome` | `toggle`, `open`, `close` | The [welcome window](@/docs/first-run.md) |
| `notifications` | `toggleDoNotDisturb`, `enableDoNotDisturb`, `disableDoNotDisturb` | [Do Not Disturb](@/docs/notifications.md#do-not-disturb) on and off, `enableDoNotDisturb` until it is switched off |
| | `enableDoNotDisturbFor(minutes: string)` | Turns it on for that many minutes; a value that is not a whole number above 0 is ignored |
| | `enableDoNotDisturbUntil(time: string)` | Turns it on until the next time the clock shows `H:mm` or `HH:mm`, today's or tomorrow's; anything else is ignored |
| | `dismissAll` | Dismisses every notification, as the `delete_sweep` button of the [sidebar](@/docs/sidebar.md) does |
| | `dismissLatest` | Dismisses the newest notification that is still a popup; nothing happens with no popup |
| | `hidePopups` | Ends every popup at once: each notification stays in the sidebar's list, and a transient one is removed |
| `renderer` | `keep` | Keeps the renderer on trial |
| | `revert` | Goes back to the renderer before it and restarts the shell |
| | `reset` | Goes back to Cairo and restarts the shell |

`renderer reset` is the way out from a terminal when a renderer leaves the screen unusable.

Like `cycleOutput`, the other `audio` functions do nothing when no sound server was running as the
shell started. The [earbang protection](@/docs/settings-sound.md) still undoes a volume step it forbids.

### Settings pages

`settings openPage` takes a page ID. These open a page of the sidebar:

`quick`, `wifi`, `network`, `bluetooth`, `displays`, `sound`, `power`, `multitasking`, `appearance`,
`apps`, `notifications`, `search`, `mouse`, `keyboard`, `devices`, `accessibility`, `privacy`,
`system`

These open a page inside one of them, with the way back to it:

| Under | Page IDs |
|---|---|
| `wifi` | `savednetworks`, `hiddennetwork`, `hotspot` |
| `network` | `vpnconnections`, `virtualconnections`, `connection` (and inside it `ipv4`, `ipv6`, `eap`), `proxy`, `firewall` (and inside it `firewallrules`) |
| `displays` | `displaycolor`, `nightlight` |
| `sound` | `volumelevels`, `soundcards` |
| `multitasking` | `overview`, `swiping` |
| `appearance` | `background`, `colors`, `fonts`, `windows`, `bar` (and inside it `utilitybuttons`, `barworkspaces`), `panels` (and inside it `dock`, `sidebars`, `cheatsheet`) |
| `apps` | `filetypes`, `windowrules` (and inside it `windowrulelist`), `games` (and inside it `gamesincluded`, `gamesexcluded`, `closekept`, `osdindicators`) |
| `mouse` | `mousedevice`, `touchpad` |
| `keyboard` | `shortcuts`, `keyoptions` |
| `privacy` | `lock`, `capture`, `mayido` (and inside it `inputrules`, `inputlog`) |
| `system` | `region`, `datetime`, `users`, `autostart`, `about`, `services`, `advanced` |

An unknown ID opens the settings where they were.

## From Hyprland

A bind runs a call like any other command:

```lua
hl.bind("SUPER + F5", hl.dsp.exec_cmd("proscenio ipc call brightness decrement"), {
    locked = true,
    repeating = true,
})
hl.bind("SUPER + F6", hl.dsp.exec_cmd("proscenio ipc call brightness increment"), {
    locked = true,
    repeating = true,
})
```

Most panels also answer a global shortcut, which needs no process per key press; see
[Global shortcuts](@/docs/shortcuts.md).
