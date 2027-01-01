+++
title = "Hyprland integration"
description = "How proscenio talks to Hyprland through its IPC sockets and Wayland protocols, and how the settings window writes Hyprland's Lua config, monitor rules, window rules and hypridle.conf."
+++

proscenio runs only on Hyprland, and works with it in three ways: it sends requests and follows
events over Hyprland's IPC sockets, it speaks four Wayland protocols of Hyprland's own, and its
settings window writes Hyprland's Lua config and reads the live values back.

## IPC

Both sockets live in `$XDG_RUNTIME_DIR/hypr/$HYPRLAND_INSTANCE_SIGNATURE/`. The code is in
`src/platform/hyprland/hypr.rs`.

### Requests

A request opens a connection to `.socket.sock`, writes the command and reads the reply until
Hyprland closes the connection. Each request has its own connection, and requests run on the main
thread, except the state snapshot described below.

| Request | Used for |
|---|---|
| `j/<query>` | Replies as JSON: `monitors`, `monitors all`, `workspaces`, `clients`, `activewindow`, `devices`, `binds`, `layers`, `cursorpos` |
| `getoption <name>` | The live value of one option; `j/getoption <name>` for JSON |
| `dispatch hl.dsp.…` | Every action on windows, workspaces, the cursor and the renderer |
| `eval <lua>` | Lua run in the live Hyprland, without writing a file |
| `reload` | Reloading the config after the settings window wrote it |
| `configerrors` | The errors of the last config load |

Dispatches use Hyprland's Lua dispatcher syntax: a function under `hl.dsp` called with a table of
arguments.

```
dispatch hl.dsp.focus({ window = "address:0x55d0c3a1b2c0" })
dispatch hl.dsp.focus({ workspace = 3 })
dispatch hl.dsp.window.move({ workspace = 4, follow = false, window = "address:0x55d0c3a1b2c0" })
dispatch hl.dsp.window.close({ window = "address:0x55d0c3a1b2c0" })
dispatch hl.dsp.cursor.move({ x = 960, y = 540 })
dispatch hl.dsp.workspace.toggle_special("special")
dispatch hl.dsp.force_renderer_reload()
```

`eval` changes the running Hyprland without touching its config. The proxy settings use it to set
the proxy variables with `hl.env`, at startup and whenever they change, so programs Hyprland starts
later inherit them. A screenshot that includes the pointer, and a focused fullscreen
window, use it to turn `cursor:hide_on_key_press` off for as long as they last.

Switching every keyboard's layout sends `switchxkblayout all <index>` over the same socket. A few
features run `hyprctl` instead: applying the cursor theme (`hyprctl setcursor`) and the sidebar's
button that reloads Hyprland and restarts the shell.

### Events

`.socket2.sock` streams one `EVENT>>DATA` line per event. The shell reads it asynchronously on the
main loop and hands each line to whoever subscribed to `Events`.

| Events | What follows |
|---|---|
| `workspace`, `focusedmon`, `createworkspace`, `destroyworkspace`, `moveworkspace`, `changeworkspaceid`, `renameworkspace`, `activespecial`, `openwindow`, `closewindow`, `movewindow`, `activewindow`, `fullscreen`, `monitoradded`, `monitorremoved`, `configreloaded`, with their `v2` forms where they have one | The state snapshot is read again |
| `urgent` | `src/services/hyprland/urgentwindows.rs` marks the window as wanting attention, and the [dock](@/docs/dock.md) marks its app; `activewindowv2` for that window, or `closewindow`, clears the mark |
| `windowtitle` | The state snapshot is read again when a game changes its title while the [game picker](@/docs/workspaces.md#the-game-picker) is open |
| `changefloatingmode` | With the data `ADDRESS,1`, a window just became floating: `src/services/hyprland/floatfit.rs` fits it, as described under [Floating windows](#floating-windows) |
| `activelayout` | The keyboard layout button changes, and the [on-screen display](@/docs/osd.md) shows the new layout. A keyboard that was just attached is switched to the layout in use instead. Without a `grp:` entry in any keyboard's xkb options, every switch the shell did not make is undone |
| `custom` with the data `proscenio-lock-key` | Posted by the lock key binds in [`binds.lua`](#lock-keys); the keyboard's `capsLock` and `numLock` are read from `j/devices`, and the [on-screen display](@/docs/osd.md) shows a lock that changed |
| `configreloaded` | The keyboard layouts are read again, the screen rounding is read again, the shortcut editors read the binds again, the [shell keys](#shell-keys) are checked against the binds, and the [close shortcut](#the-close-shortcut) is applied again |
| `bell` | The screen flashes, when `accessibility.flashOnBell` is on |

### The state snapshot

`src/services/hyprland/hyprstate.rs` keeps one snapshot of Hyprland's state for the whole shell:
`monitors`, `workspaces` and `clients`. After each event in the first row above, it reads all three on a worker
thread and notifies its subscribers when the reply lands. Events that arrive while a read is under
way fold into one more read. The bar's workspace indicator, the wallpaper's
[parallax](@/docs/background.md), the list of game windows (`src/services/hyprland/games.rs`) and the
fullscreen handling described in [Architecture](@/docs/architecture.md) read this snapshot.

### Floating windows

A window that switches from tiled to floating keeps the size it had when it mapped, which can be the
whole tiled area. The shell compares that size with the work area of the window's monitor: the
monitor's pixel size divided by its scale, minus the area reserved by layer surfaces such as the
bar. An axis larger than 85 % of the work area becomes 70 % of it, rounded down. The window
is also checked for position: its rectangle, grown upward by the height of the
[title bar](@/docs/title-bars.md) when the Hyprland plugin is loaded (`plugin:proscenio_hyprland:bars:height`), has to
lie inside the work area. When either axis changed or the window sticks out of the work area, it is
resized and centered. A window that fits in both size and position is left alone, so a geometry given to a
floating window earlier stays.

### The close shortcut

`src/services/hyprland/closeguard.rs` keeps the key that closes the active window from closing a
window of an app listed under **Apps the close shortcut leaves open** on the
[Games](@/docs/settings-apps.md#games) page (`apps.closeShortcutKeptClasses` in `config.toml`). Nothing is
written to the Hyprland config; the shell runs `eval` at startup, when the list changes, and after
every `configreloaded`, because a reload restores the binds and the globals of the config files.

With an empty list the shell leaves the binds alone. Otherwise it sets the Lua global
`proscenio_kept_classes`, a table with each class as a key, and reads `j/binds`. Each bind whose
dispatcher is `close` is unbound and bound again to a function that does nothing while the active
window's class is in the table, and closes the window otherwise. The new bind has the same keys,
description and flags (`repeating`, `locked`, `release`, `non_consuming`, `long_press`,
`allow_input_capture`), so the shortcut editors and the cheatsheet list it as before. A bind is left
as it is when it is in a submap, is a mouse bind, or shares its modifiers and key with another bind;
a bind by key code is written as `code:<number>`. `j/binds` does not report the arguments of a
dispatcher, so every `close` bind counts as one that closes the active window, and the options it
does not report (`transparent`, `ignore_mods`, `dont_inhibit`, `device`) are not carried over. A
replaced bind is a function, not a close bind, so applying the list again does not replace it a
second time. Emptying the list sets the table to an empty one, which is enough for the replaced
binds to close every window again. The replaced binds keep working when the shell exits. The dock,
the overview, title bar buttons and every other way to close a window do not use the key bind and
are not affected.

## Wayland protocols

| Protocol | Code | Used for |
|---|---|---|
| `hyprland-global-shortcuts-v1` | `src/platform/wayland/shortcuts.rs` | Publishing every shell action as a global shortcut |
| `hyprland-focus-grab-v1` | `src/platform/wayland/grab.rs` | Closing a panel on a click outside it |
| `hyprland-toplevel-export-v1` | `src/platform/wayland/capture.rs` | Window previews in the overview and the dock |
| `hyprland-lock-notify-v1` | `src/platform/wayland/locknotify.rs` | Following the session's lock state |
| `linux-dmabuf-v1` | `src/platform/wayland/capture.rs` | Receiving those previews as GPU buffers |

The XML is vendored in `protocols/` and turned into client code at build time with `wayland-scanner`.
The shortcuts and the lock notifications open a Wayland connection of their own; the focus grab and
the previews use GTK's connection with an event queue of their own. Each socket is watched on the
GLib loop. The layer surfaces and the lock screen come through gtk4-layer-shell, which speaks
`wlr-layer-shell-unstable-v1` and `ext-session-lock-v1`.

### Global shortcuts

Every action the shell registers in `src/core/actions.rs` is published with the app id `proscenio`,
its name and a description. A Hyprland bind fires one with `hl.dsp.global("proscenio:<name>")`.
Both the press and the release arrive, so an action can also do something on release: the workspace
numbers show while their key is held. [Shortcuts](@/docs/shortcuts.md) lists the actions.

### Focus grab

Each panel that closes on an outside click holds a grab with its own surface, plus the on-screen
keyboard's while it is open, and closes when Hyprland clears the grab.
[Architecture](@/docs/architecture.md) has the details.

### Window previews

A preview asks Hyprland to capture one window, named by its address. When the compositor offers a
format and modifier that both GTK and the GPU can sample, checked through Vulkan, the frame arrives in
a GPU buffer allocated with GBM; otherwise it arrives in shared memory. A preview that stays open asks
for the next frame at most 30 times a second.

### Lock state

Hyprland reports when the session locks and unlocks. Once the shell's own [lock screen](@/docs/lock.md)
holds the lock and Hyprland then reports the session unlocked, the shell releases its lock as well.

## Writing Hyprland's config {#writing-hyprlands-config}

The settings window keeps everything it changes in Hyprland's config in one Lua file per area, under
`~/.config/hypr/settings/`. Hyprland applies them only if its config loads that folder, last so that
a change made in the settings window wins; when `hyprland.lua` does not, the shell adds a block that
does, as [Building and installing](@/docs/installing.md#hyprlands-config) shows. The code is in
`src/platform/hyprland/hyprconfig.rs` and the modules next to it.

A change reads the area's file, edits its text and writes it back. When the file exists but cannot
be read, or is read-only, nothing is written. The new text goes to `<file>.part` next to the file,
following a symbolic link to its target, with the file's permissions, is flushed to disk and then
replaces the file in one rename, so a failed write leaves the old file whole. When the file's folder
does not allow creating `<file>.part`, the file is written in place. Moving lines between the area
files at start writes nothing while any of them cannot be read.

| File | Holds |
|---|---|
| `appearance.lua` | Window options (borders, rounding, blur, shadows, dimming, opacity), the border color lines, the shadow and glow color lines, the fullscreen window rules, the title bar button side and window lines, the cursor and icon theme variables, the workspace group rules |
| `displays.lua` | HDR, linear light blending, VRR, tearing and XWayland scaling, waking the screens on input, the monitor rules and the primary display |
| `multitasking.lua` | Layout, gap, snapping, focus, workspace and workspace swipe options, and smart gaps |
| `keyboard.lua` | Layouts, variants, XKB options, Num Lock at start, binds resolved by symbol |
| `accessibility.lua` | Animations, key repeat, zoom, the screen shader, the bell sound |
| `mouse.lua` | Pointer and touchpad options, and gestures |
| `devices.lua` | Per-device input settings |
| `apps.lua` | Window rules |
| `games.lua` | The game rules |
| `binds.lua` | The workspace number and arrow binds, the lock key binds, the binds of the shell's own keys, then the changed shortcuts; see [Workspace groups](#workspace-groups), [Lock keys](#lock-keys) and [Shell keys](#shell-keys) |
| `other.lua` | Anything that belongs to no page |

### Default config

The package installs `/usr/share/proscenio/hyprland/defaults.lua`, `bindlibrary.lua` and `shell.lua`.
A `hyprland.lua` that [loads the defaults](@/docs/installing.md#hyprlands-config) gets, before the files of
`~/.config/hypr/settings/`:

- the bind library, which defines `rebind`, `alsobind`, `unbind` and the `shortcut` function that the
  changed-shortcut lines of `binds.lua` call;
- the theme colors of `~/.config/hypr/hyprland/colors.lua`, when that file exists (see
  [App color files](@/docs/colors.md#app-color-files));
- `shell.lua`, the rules and binds the shell needs from Hyprland (see [Shell rules and binds](#shell-rules-and-binds));
- a monitor rule that uses each display's preferred mode and scale, gaps of 4 and 8, a border of 2,
  rounding of 10, the dwindle layout, the `us` layout, natural scrolling on touchpads, a
  three-finger horizontal swipe between workspaces, a rule that ignores maximize requests, and no
  Hyprland logo, splash, default wallpaper or donation and update notices;
- these binds:

| Keys | Does |
|---|---|
| Super + Return, Super + T | Opens the terminal of [**Terminal**](@/docs/settings-apps.md#terminal), through `proscenio ipc call terminal open` |
| Ctrl + Shift + Esc | Opens the task manager, `missioncenter` |
| Super + Q | Closes the window |
| Super + W | Toggles floating |
| Super + D | Toggles fullscreen |
| Super + J | Toggles the dwindle split |
| Super + P | Pins the window |
| Super + arrows | Focuses the window in that direction |
| Super + Shift + Up, Super + Shift + Down | Moves the window in that direction |
| Super + left mouse button, dragging | Moves the window |
| Super + right mouse button, dragging | Resizes the window |

The [default keys](@/docs/shortcuts.md#default-keys) of the shell and the workspace number keys come from
`binds.lua` as before. A change in the settings window is written to `settings/` and wins over these
defaults.

### Shell rules and binds

`/usr/share/proscenio/hyprland/shell.lua` holds what the shell needs from Hyprland whatever the rest
of the config is:

- layer rules for the `proscenio:*` namespaces: blur behind every shell surface and its popups, the
  opening animation of the bar, dock, cheatsheet, on-screen keyboard, notification popups, screen corners,
  reload popup and right sidebar, no animation for the action center, overview, overlay, polkit prompt,
  region selector, screenshot and session screen, and the alpha threshold of the popups, media controls,
  volume mixer, overlay and session screen;
- a window rule, `float-proscenio-settings`, that floats and centers the [settings window](@/docs/settings.md);
- Super + F: with the [title bar plugin](@/docs/title-bars.md#fullscreen-toggle) loaded, stretches a
  floating window over the work area and puts it back, and switches the workspace of a tiled window to
  `monocle` and back; without it, toggles Hyprland's maximized state of the window;
- Super + Shift + Left and Super + Shift + Right: cycle to the previous or next window, repeating while held.
  In a `monocle` workspace they use the layout's `cycleprev` and `cyclenext`, which raise the window they focus.

The default config loads the file. A config of your own loads it the same way, before its own rules so
they can override it:

```lua
if io.open("/usr/share/proscenio/hyprland/shell.lua") then
    dofile("/usr/share/proscenio/hyprland/shell.lua")
end
```

### Options

Each option is one line in its area's file. The option's path becomes nested tables, and a dash in a
name becomes an underscore:

```lua
hl.config({ general = { gaps_in = 4 } })
hl.config({ input = { touchpad = { tap_to_click = true } } })
hl.config({ general = { layout = "master" } })
```

`true`, `false` and numbers are written bare, anything else as a quoted string. Setting an option
replaces its line, or appends one if the file has none, and leaves every other line as it is, so the
files can be edited by hand.

A page reads its options' live values with `j/getoption`, taking whichever of the `int`, `float`,
`bool`, `str`, `css` or `vec2` fields the reply carries. Changes made in quick succession are written
together 50 ms after the last one, followed by a `reload`, and the page then reads the values again.

### Line sets

Some controls add or remove a fixed set of lines, and show as on only when every line is present.

| Switch | Lines |
|---|---|
| Smart gaps (`multitasking.lua`) | Workspace rules that set no gaps on the workspaces matching `w[tv1]` and `f[1]`, and window rules that take the border and rounding off tiled windows there |
| Keep fullscreen windows opaque (`appearance.lua`) | `hl.window_rule({ name = "opaque-fullscreen", match = { fullscreen = true }, opacity = "1 override 1 override" })` |
| Keep fullscreen windows undimmed (`appearance.lua`) | `hl.window_rule({ name = "no-dim-fullscreen", match = { fullscreen = true }, no_dim = true })` |
| Title bars, shown as off while the line is present (`appearance.lua`) | `for _, plugin in ipairs(hl.get_loaded_plugins()) do if plugin.name == "proscenio_hyprland" then hl.config({ plugin = { proscenio_hyprland = { bars = { enabled = false } } } }) end end` |
| Button side set to Left (`appearance.lua`) | `for _, plugin in ipairs(hl.get_loaded_plugins()) do if plugin.name == "proscenio_hyprland" then hl.config({ plugin = { proscenio_hyprland = { bars = { button_side = "left" } } } }) end end` |
| Title bars shown on All windows (`appearance.lua`) | `for _, plugin in ipairs(hl.get_loaded_plugins()) do if plugin.name == "proscenio_hyprland" then hl.config({ plugin = { proscenio_hyprland = { bars = { behavior = "all" } } } }) end end` |

### Border colors

Window border colors come from the wallpaper palette, and are written as guarded lines in
`appearance.lua`:

```lua
if border_colors and border_colors.primary then hl.config({ general = { col = { active_border = "rgba(" .. border_colors.primary .. "CC)" } } }) end
```

`border_colors` is a Lua table of six-digit hex colors that the Hyprland config has to define; the
guard leaves the border alone when the table or the key is missing. The settings window picks the key
(`active` or `inactive` by default, or `outline`, `outline_variant`, `primary`, `secondary` or
`tertiary`) and the two-digit alpha after it. Until a line exists, it starts from `active` at `77`
for the focused window's border and `inactive` at `33` for the others.

### Shadow color

The shadow color is one plain line in `appearance.lua`; the settings window stores only the two-digit
alpha, and the color is always black:

```lua
hl.config({ decoration = { shadow = { color = "rgba(00000080)" } } })
```

Until the line exists, the settings window shows `20`, the alpha of the dotfiles' shadow color.

### Glow color

The glow color is one guarded line in `appearance.lua`; the settings window stores only the two-digit
alpha, and the color is the palette's `primary`:

```lua
if border_colors and border_colors.primary then hl.config({ decoration = { glow = { color = "rgba(" .. border_colors.primary .. "80)" } } }) end
```

Until the line exists, the alpha is the `EE` of the generated colors file.

### Title bar colors

The [color run](@/docs/colors.md#gtk-and-qt) and the shell's start write the
[title bar colors](@/docs/title-bars.md#the-bars-colors) as one guarded line in `appearance.lua`, when the
colors differ from the line already there:

```lua
for _, plugin in ipairs(hl.get_loaded_plugins()) do if plugin.name == "proscenio_hyprland" then hl.config({ plugin = { proscenio_hyprland = { bars = { color = "rgb(211f26)", inactive_color = "rgb(211f26)", title_color = "rgb(e6e0e9)", inactive_title_color = "rgb(cac4d0)", close_color = "rgb(f2b8b5)" } } } }) end end
```

### Workspace groups

Each display gets its own group of `bar.workspaces.shown` workspaces, the number of cells the bar's
[workspace row](@/docs/workspaces.md) shows. The shell writes the rules that pin each group to its display
and the number and arrow binds that follow the groups.

The rules are a block in `appearance.lua`. With 5 and two displays:

```lua
hl.workspace_rule({ workspace = "1", monitor = "DP-1", persistent = true, default = true })
hl.workspace_rule({ workspace = "2", monitor = "DP-1", persistent = true })
-- … 3 to 5 on DP-1
hl.workspace_rule({ workspace = "6", monitor = "DP-2", persistent = true, default = true })
-- … 7 to 10 on DP-2
```

`default` makes the group's first workspace the one the display starts on. Hyprland skips the rules
of a display that is not connected.

The binds are a block at the top of `binds.lua`, between the lines `-- proscenio workspace keys` and
`-- end proscenio workspace keys`; the `shortcut` lines of the Shortcuts page follow it. With 5 and
two displays it holds the group size, a table of each display's first workspace, and the binds:

```lua
do
    local size = 5
    local starts = { ["DP-1"] = 1, ["DP-2"] = 6 }
    -- … find_group_start, find_workspace_in_group, find_adjacent_workspace, send and focus,
    -- … then four loops of five binds, one loop of the arrow binds and the Up and Down binds
end
```

The number binds are Super with the keys 1 to 5 and with the matching keypad key codes, described
`Workspace: Focus <n>`, and the same with Super and Alt, described `Window: Send to workspace <n>`,
which moves the focused window without following it. Group sizes above 10 get ten keys, 1 to 9 and
0. The arrow binds are Ctrl + Super with Left, H, Right and L, described
`Workspace: Focus left adjacent` and `Workspace: Focus right adjacent`, and the same with Alt,
described `Window: Send to left adjacent workspace and follow` and `Window: Send to right adjacent
workspace and follow`, which moves the focused window and follows it. Ctrl + Super + Up and
Ctrl + Super + Down go to the group's first and last workspace, described
`Workspace: Focus first in group` and `Workspace: Focus last in group`.

When a key is pressed, the group is the one of the focused display: `starts[<focused display>]` up
to that plus the size minus 1. Number key n goes to the nth workspace of the group, so Super + 3 on
DP-2 goes to workspace 8 whichever workspace DP-2 shows. Left, H, Right and L go to the previous
or next workspace of the group and wraps at its ends. When the display shows a workspace outside its group,
Right and L go to the group's first workspace and Left and H to its last. A display without an entry
uses the group of the focused workspace, `floor((id - 1) / size) * size + 1`. A config that loads
`settings/` and defines `shortcut` gets the binds without anything else.

The shell rewrites the rules and the binds one second after it starts, after `bar.workspaces.shown`
changes, and after Hyprland's `monitoradded`, `monitoraddedv2` and `configreloaded` events, counting
the second from the last of several in a row, and reloads Hyprland only when a text changed. It
writes nothing while Hyprland does not answer the `monitors all` request. The rules are written
first, the binds after them. Both blocks are rewritten in place; the binds block returns to the top
of `binds.lua` if it was moved. Only lines of exactly the shape above belong to the rules; a
workspace rule with other keys is left alone. A leftover `settings/workspaces.lua` is deleted.

Hyprland does not switch a display to its `default` workspace on reload. After the reload that
follows a changed block, the shell switches every display that is on and not mirroring, and whose
active workspace lies outside its own group, to the first workspace of that group, then focuses the
display that had focus. Special workspaces are not touched, and a plain `configreloaded` moves
nothing.

A display keeps the group its rules already give it, read back from the block, also while it is
unplugged, off or mirroring. Displays without one get the next groups: the main display
(`WAYLANDDRV_PRIMARY_MONITOR` in `displays.lua`, when it is on) first, then the others by connector
type and number, the order the Displays page uses to pick a main display. A display that is off or
mirrors another one gets no new group. The code is in `src/platform/hyprland/workspacegroups.rs`,
`src/platform/hyprland/workspacekeys.rs` and `src/services/hyprland/workspacegroups.rs`.

### Lock keys

Hyprland has no event for Caps Lock and Num Lock, so `binds.lua` holds a second block, between the
lines `-- proscenio lock keys` and `-- end proscenio lock keys`, that binds both keys to a custom
event:

```lua
-- proscenio lock keys
hl.bind("Caps_Lock", hl.dsp.event("proscenio-lock-key"), { release = true, non_consuming = true, ignore_mods = true })
hl.bind("Num_Lock", hl.dsp.event("proscenio-lock-key"), { release = true, non_consuming = true, ignore_mods = true })
-- end proscenio lock keys
```

The binds fire on release without consuming the key, whatever modifiers are held. The shell checks
the block once when it starts. A missing block is written at the top of the file, a different one
is replaced where it stands, and Hyprland reloads only when the text changed. The block carries no
description, so the Shortcuts page neither lists it nor drops it. The code is in
`src/platform/hyprland/lockkeys.rs` and `src/services/hyprland/lockkeys.rs`.

### Shell keys

`binds.lua` holds a third block, between the lines `-- proscenio shell keys` and
`-- end proscenio shell keys`, with the [default keys](@/docs/shortcuts.md#default-keys) of the shell's own
features. After a few local functions it has one line per key; a key can have several binds:

```lua
-- proscenio shell keys
do
    …
    claim("SUPER + Tab", { hl.dsp.global("proscenio:overviewWorkspacesToggle"), { description = "Shell: Toggle overview" } })
    claim("SUPER + Space", { hl.dsp.global("proscenio:xkbLayoutNext"), { locked = true, description = "Input: Switch keyboard layout" } }, { hl.dsp.exec_cmd("proscenio ipc show >/dev/null 2>&1 || hyprctl switchxkblayout all next"), { locked = true } })
    …
end
-- end proscenio shell keys
```

The shell binds a key only while nothing else binds it. Binds inside a submap do not count, unless
they work in every submap. The block is above the `shortcut` lines and loads after the defaults and
the custom files, and the decision is made in two places:

- `claim` makes it each time the config loads, when the config has the bind library of
  [hypr-dots](https://github.com/The1fEst/hypr-dots), which knows every bind made before the block. A
  key that another bind holds is not bound. When a `shortcut` line moves that bind away, the shell's
  bind takes the key; when a `shortcut` line names the shell's shortcut, it goes to the keys of that
  line.
- The shell compares the block with `j/binds` at start, after every `configreloaded` and when **Shell
  shortcuts** changes. A key with more binds than the block gives it, or bound by its key code, such as
  `SUPER + code:23` for Super + Tab, belongs to something else. Its line starts with `reserve` in place
  of `claim`, which does not bind it, and turns back once the key is free.

The lines of Super + G and Super + Alt + G, the two game [shortcuts](@/docs/shortcuts.md#games), are there
only while **Recognize games** is on. With [**Shell shortcuts**](@/docs/settings-input.md#keyboard-shortcuts)
off, there is no block at all. A key changed or removed on the Keyboard page stays so when either is
switched off and on again.

A missing block is written at the top of the file, a different one is replaced where it stands, and
Hyprland reloads only when the text changed. A hand-written line below the block, such as an
`alsobind` from a shell key to its own key code, can make each version of the block ask for the
other; the shell then keeps the second one. The code is in `src/platform/hyprland/shellkeys.rs` and
`src/services/hyprland/shellkeys.rs`.

### Monitor rules

`displays.lua` holds one block per display:

```lua
hl.monitor({
	output = "DP-1",
	mode = "2560x1440@144.00",
	position = "0x0",
	scale = 1,
	transform = 0,
	bitdepth = 10,
	cm = "srgb",
})
hl.env("WAYLANDDRV_PRIMARY_MONITOR", "DP-1")
```

A change rewrites only the keys it touches inside the display's block, or adds a block for a display
that has none. Each write carries the display's whole running state, its mode, position, scale,
transform, bit depth and color mode, so the rule never leaves Hyprland to guess the rest. Turning a
display off writes `disabled = true`. The primary display is the `WAYLANDDRV_PRIMARY_MONITOR`
variable, and moving displays around writes their positions relative to it, so the primary display
stays at `0x0`. After each write the shell reloads Hyprland and reads `j/monitors all` again.

### Window rules

`apps.lua` holds window rules, one per line, matched on the window class:

```lua
hl.window_rule({ match = { class = "^(kitty)$" }, float = true })
hl.window_rule({ match = { class = "^(steam)$" }, workspace = "3" })
```

The settings window lists only the lines in exactly this shape, and leaves other lines in the file
alone. Adding a rule for a class and a rule name it already has replaces that line. The class is
written with regular expression characters escaped and the value as an escaped Lua string, so a
class matches only itself: `org.kde.dolphin` becomes `"^(org\\.kde\\.dolphin)$"`.

### Game rules

`games.lua` holds the rules of the Games page. A window whose class matches is tagged
`proscenio-game`; the tag then decides where the window goes. The lines come in this order, and the
settings window rewrites them in this order wherever they sit among your own lines:

```lua
hl.window_rule({ match = { class = "^(steam_app_.*|gamescope)$" }, tag = "+proscenio-game" })
hl.window_rule({ match = { class = "^(dota2)$" }, tag = "+proscenio-game" })
hl.window_rule({ match = { class = "^(steam_app_2)$" }, tag = "-proscenio-game" })
hl.window_rule({ match = { tag = "proscenio-game" }, workspace = "special:proscenio-games", suppress_event = "fullscreenoutput" })
hl.window_rule({ match = { tag = "proscenio-game" }, content = "game", immediate = true })
hl.workspace_rule({ workspace = "special:proscenio-games", monitor = "DP-2" })
```

The first line is always present. One line per class treated as a game follows it, then one
per class that is not, then the lines of the rows that are on: the workspace, with
`special:proscenio-games silent` when it opens in the background, with `suppress_event = "fullscreenoutput"` so
a game that asks for a display of its own stays on the workspace; the content and tearing rule; and
the workspace rule that binds the workspace to a display. **Main display** writes
`monitor = os.getenv("WAYLANDDRV_PRIMARY_MONITOR")` in place of a display name; the variable comes from
`displays.lua`, which loads before `games.lua`. A class is written with regular expression
characters escaped, like the window rules above. With the main switch off, every line carries
`enabled = false` as its first key; with nothing set at all, the file has none of these lines.

Hyprland applies tag lines in order, so the lines that add the tag come before those that remove it,
and those before the lines that match the tag. A `monitor` on a workspace rule applies to a special
workspace too: when Hyprland creates `special:proscenio-games` it uses the rule's display if that
display is connected, and the display of the window that triggered it otherwise. Lines of any other
shape in the file are left alone.

The rules send every game to the one workspace; the shell keeps a single game on it, as described under
[several games on the games workspace](@/docs/workspaces.md#several-games-on-the-games-workspace), because
Hyprland keeps one fullscreen window per workspace. It does this with `dispatch` calls that move games to
`special:minimized-<address>` and give fullscreen back, and writes nothing to the Hyprland config.

### Devices, gestures, shortcuts and environment

| What | Where | Line |
|---|---|---|
| One input device | `devices.lua` | `hl.device({ name = "<device>", <key> = <value> })`, one line per setting |
| Gestures | `mouse.lua` | `hl.gesture({ … })` |
| Shortcuts | `binds.lua` | `shortcut("<Category>: <Name>", "<keys>", "<keys>")`, one per changed shortcut |
| Cursor and icon themes | `appearance.lua` | `hl.env("XCURSOR_THEME", …)`, `hl.env("XCURSOR_SIZE", …)`, `hl.env("QT_ICON_THEME", …)`, and a `hyprland.start` hook that runs `hyprctl setcursor` |

The gestures page also lists the gestures in `~/.config/hypr/hyprland/general.lua`; removing one of
those writes the same gesture with `action = "unset"`. After a gesture change the shell reloads
Hyprland and reads `configerrors`: if a fresh error names `hl.gesture`, it puts the previous file back
and reloads again.

A shortcut line names the shortcut by its description and gives up to two key combinations, with
`false` for an empty slot. `shortcut` is not part of Hyprland's API: the Hyprland config that loads
`binds.lua` has to define it. The shortcut editors read the current binds from `j/binds`, skipping
binds without a description and binds inside a submap.

### At startup

Before anything else reads them, the shell tidies the files:

1. If `~/.config/hypr/settings.lua` exists, its statements are split into the area files by what they
   are: options go to their page's file, monitor rules to `displays.lua`, window rules to `apps.lua`,
   and so on. The file is then renamed to `settings.lua.bak`.
2. An option line found in a file other than its page's moves to that page's file, unless that file
   already sets the option.
3. A guarded `proscenio_hyprland` bars line drops `close_icon_color`, `minimize_color`,
   `minimize_icon_color`, `maximize_color`, `maximize_icon_color` and `inactive_button_color`, which
   the plugin does not register and Hyprland would report as config errors. A line left with no
   options is removed.

## hypridle.conf {#hypridleconf}

Idle timeouts go to `~/.config/hypr/hypridle.conf`, the file `hypridle` reads. The shell edits that
file, and when it does not exist creates it with the written keys. A file it creates, or one whose
lock timeout or lock before sleep it sets, gets a `lock_cmd` that dispatches the `proscenio:lock`
global, unless it already has a `lock_cmd` or a `source` line. It finds each `listener` block by
what its `on-timeout` command does:

| Timeout | Recognized by | Written as |
|---|---|---|
| Screen off | a command containing `dpms` | `hyprctl dispatch 'hl.dsp.dpms({ action = "disable" })'`, with the matching `enable` as `on-resume` |
| Lock | a lock command: `loginctl lock-session`, `hyprlock`, `swaylock`, `gtklock`, `waylock`, `$lock_cmd`, `proscenio ipc call lock activate` or the `proscenio:lock` global | `$lock_cmd` if the file defines it, or `loginctl lock-session` |
| Suspend | a command containing `suspend` | `$suspend_cmd` if the file defines it, or `systemctl suspend \|\| loginctl suspend` |

Changing a timeout rewrites the `timeout` line of its block, a timeout of zero removes the block, and
a missing block is added at the end. The settings also set keys in the `general` block:
`before_sleep_cmd = loginctl lock-session` to lock before sleep, and `ignore_dbus_inhibit`,
`ignore_systemd_inhibit` and `ignore_wayland_inhibit` set to `true` when idle should ignore those
inhibitors. After a write the shell restarts `hypridle.service` with `systemctl --user`.
