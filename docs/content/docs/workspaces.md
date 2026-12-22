+++
title = "Workspaces"
description = "The workspace indicator in the middle of the bar, what its pills, dots, numbers and app icons mean, how it shows the special workspace and running games, how to click, scroll and hold Super on it, and how to switch to a game."
+++

The middle group of the [bar](@/docs/bar.md) is a row of workspace cells, one per workspace ID. A capsule
marks the active workspace, a tinted band joins the workspaces that hold windows, and each cell shows
a dot, a number or the icon of its biggest window.

![The workspace indicator with workspace 2 active and app icons on the occupied workspaces 3 and 4](/img/screenshots/workspaces.webp)

Each bar follows the active workspace of its own screen.

## Which workspaces it shows

The row has `bar.workspaces.shown` cells (5 by default). It shows the block of that many IDs that
holds the screen's active workspace: with 5 cells, workspaces 1 to 5 while workspace 3 is active, 11
to 15 while workspace 13 is. Moving into another block brings in the whole next block.

Each cell is 26 px wide, so the default row is 130 px. On a [vertical bar](@/docs/bar.md) the cells stack
into a column.

## A block of workspaces per display

The same number sets Hyprland's workspace groups: each display keeps one block of
`bar.workspaces.shown` workspaces, so its bar shows its own block. With the default of 5 and two
displays, the main display holds workspaces 1 to 5 and starts on 1, the other display 6 to 10 and
starts on 6.

The shell writes the rules that pin each block to its display to
`~/.config/hypr/settings/appearance.lua`, and the Super + number, Super + Alt + number and
Ctrl + Super + arrow binds, which follow the block of the focused display, to
`~/.config/hypr/settings/binds.lua`, when it starts, when the number changes, and when Hyprland adds a display or reloads its config.
[Hyprland](@/docs/hyprland.md#workspace-groups) shows the lines.

The blocks are handed out in this order:

1. A connected display that already has a block keeps it, also while it is off or mirroring.
2. The main display, as set on the [Displays page](@/docs/settings-displays.md), takes first, then the
   other displays by connector type, `DP`, `HDMI`, `DVI`, `eDP`, `LVDS`, `VGA` and then any other,
   and by the number at the end of the name within a type.
3. A display without a block takes the lowest block whose display is not connected, and starts on
   that block's first workspace. When every block belongs to a connected display, it gets a new
   block after the last one.

A display that is off or mirrors another one gets no new block until it shows its own workspaces.
Choosing another main display later moves no block.

## Occupied workspaces

A workspace counts as occupied while Hyprland reports at least one window on it.

Occupied workspaces sit on a band in the secondary container color at 60 % opacity. Neighbors join:
the band of an occupied cell reaches half a cell into an occupied neighbor, so a run of occupied
workspaces reads as one capsule. When a workspace fills or empties, its part of the band grows out of
the cell's center or shrinks back into it over 350 ms.

## The active workspace

A capsule in the primary color, 22 px thick, sits on the active workspace. When the active workspace
changes, its leading end moves there in 100 ms and its trailing end follows in 300 ms, so the capsule
stretches across the cells in between and then catches up.

The dot or number under the capsule is drawn in a color that reads on the primary color, and so is
any mark the capsule passes over while it stretches.

## The hover indicator

A second capsule in the primary color follows the pointer cell by cell, using the same stretch. It
never disappears: when the pointer leaves the row it slides back under the active workspace.

| State | Its opacity |
|---|---|
| resting | 16 % |
| pointer over the row | 24 % |
| button held | 34 % |

## Dots, numbers and app icons

Each cell shows a 4.7 px dot or a number, and the two fade into each other over 200 ms. A mark is in
the on-secondary-container color on an occupied workspace and in a dimmer color on an empty one.

A cell shows its number:

- while Super is held (see below), on every cell;
- with **Always show numbers** (`bar.workspaces.alwaysShowNumbers`) on, on every cell that has no app
  icon to show.

Otherwise, it shows a dot.

### Numbers

The label is the workspace ID, or the entry for that ID in `bar.workspaces.numberMap`: the first
entry labels workspace 1, the second workspace 2, and so on. An empty entry, or an ID past the end of
the list, falls back to the number. **Number style** on the settings page fills the map with one of
three sets:

| Number style | Labels |
|---|---|
| Normal | the IDs |
| Han chars | 一, 二, 三 … 二十 |
| Roman | I, II, III … XX |

Labels are 15 px tall, 2 px smaller per character past the first, except `10`, which keeps the full
size. **Nerd Font for workspace numbers** (`bar.workspaces.useNerdFont`) draws them in the Nerd Font
set under `appearance.fonts.iconNerd` instead of the main font.

### App icons

With **Show app icons** (`bar.workspaces.showAppIcons`, off by default), each workspace with windows
shows the icon of its biggest window, by area, as an 18 px circle over the cell's mark.

The icon comes from the window's class: a desktop entry whose ID or name matches it, then a short
table of known mismatches (Steam games, Minecraft, VS Code and a few others), then the icon theme
under several spellings of the class. `application-x-executable` stands in when nothing matches.

Icons are recolored toward the theme while keeping their own light and dark: 80 % of the way with
**Tint app icons** (`bar.workspaces.monochromeIcons`, off by default), 50 % with it off. The tint is
the on-secondary-container color in dark mode and the on-primary color in light mode.

## The special workspace

While the screen has a special workspace open, the regular cells blur, darken and shrink slightly,
and a primary-colored pill with the special workspace's name takes their place, without its
`special:` prefix, in upper case, with dashes and underscores shown as spaces and a leading
`proscenio-` dropped: `special:proscenio-games` reads `GAMES`, `special:my-notes` reads `MY NOTES`.
On a vertical bar the pill reads `S`. Pointing at the row brings the regular
cells back into focus for as long as the pointer stays; leaving blurs them again.

## The games cell

With **Show games in the bar** (`bar.workspaces.showGames`, off by default), the row ends with one
more 26 px cell, 4 px from the last workspace, while at least one game window is open: a filled
joystick icon on a circle in the same color as the occupied band. A game is a window with the
Hyprland tag `proscenio-game`, which the [Games page](@/docs/settings-apps.md#games) gives to game windows,
Steam games included. Hyprland announces no tag changes, so a tag set by hand counts from the next
window, workspace or focus change.

While the screen shows `special:proscenio-games`, the circle fills with the primary color over
200 ms, the way the active workspace is marked. The hover indicator reaches this cell too. An open
special workspace does not blur or cover it: the name pill stays within the workspace cells, and a
name too long for them is cut off with an ellipsis. A click on it
[switches to a game](#switching-to-a-game).

## Switching to a game

The `gamesToggle` [shortcut](@/docs/shortcuts.md#games), its [IPC](@/docs/ipc.md) twin `games toggle` and a click
on the games cell do the same. The shortcut and the IPC function also work while the bar shows no
games cell.

| Games open | What happens |
|---|---|
| none, with **Recognize games** and **Send games to their own workspace** on | nothing |
| none, with either of them off | the shell's [games settings](@/docs/settings-apps.md#games) open |
| one or several, and one of them has the focus on a special workspace | that workspace hides |
| one, otherwise | the game is shown and focused |
| several, otherwise | the game picker opens |

From inside one of several games on a special workspace, using the shortcut twice hides the games
and then opens the picker with the last focused game selected.

Showing a game focuses its window wherever it is. A game on the games workspace opens there on the
display the [Display](@/docs/settings-apps.md#games) choice names; with **Automatic**, the games workspace
moves to the monitor that has the focus and opens there. A game that opens on its own appears on
the main display with **Automatic**, unless **Open in the background** is on. A game on another
special workspace opens on the monitor that workspace belongs to. A special workspace lying over a
game on a regular workspace is hidden first.

### Several games on the games workspace

While games have a workspace of their own, `special:proscenio-games` holds one game at a time, because
Hyprland keeps a single fullscreen window per workspace. Showing a game puts every other game on that
workspace away to `special:minimized-<address>`, one workspace per window, and moves the chosen one,
and the away windows of its game, to the games workspace. A game that opens on the games workspace
while another game is there, and a window marked with `gameMarkToggle`, replace the earlier game in
the same way. A window that was fullscreen is fullscreen afterwards; a game taken out of fullscreen
by hand stays windowed.

Windows of one game never push each other away: two windows are one game when they share the process
id or the class, except the class `gamescope`, which only the process id can tell apart. A game that
is away counts as minimized in the [dock](@/docs/dock.md#apps). Focusing it from the dock, the [game
picker](#the-game-picker), the exit prompt or `gamesToggle` returns it to the games workspace,
together with its minimized windows of the same game, on the display that workspace is on, which
with **Automatic** is the focused one. Showing a game with a display chosen focuses that display
first, so that putting the other games away does not resize them on another display. Without a
workspace of their own, a minimized game moves to the active workspace of the focused monitor like
any other window.

### The game picker

The picker is a dialog in the middle of the focused monitor, over a dimmed screen, with one card per
game: a live picture of the window, the application's icon and the window's title. The icon stands
in for the picture until the first frame arrives and after three failed captures in a row, which are
retried every second. A picture is 300 px wide, and narrower when the cards would take more than
90 % of the screen's width, down to 80 px.

The cards are ordered by when the games last had the focus, and the latest one without the focus is
selected at first. A game that opens meanwhile gets a card at the end, a game that closes loses its
card, and the picker closes with the last one.

| Input | Action |
|---|---|
| Right, Tab | selects the next card, wrapping around |
| Left, Shift + Tab | selects the previous one |
| Enter | shows the selected game |
| Click on a card | shows that game |
| Escape, a click outside, `gamesToggle` again | closes the picker |

Locking the session and disconnecting the picker's monitor close it too. While the session is
locked, `gamesToggle` does nothing.

The code is in `src/panels/gamepicker.rs` and the layer namespace is `proscenio:gamePicker`. The
window, its focus grab and its [captures](@/docs/dock.md#how-windows-are-captured) exist only while the
picker is open.

## Input

| Input | Action |
|---|---|
| Left click | focuses the workspace under the pointer; on the games cell, [switches to a game](#switching-to-a-game), a double click counting once |
| Right click | opens or closes the [overview](@/docs/overview.md) |
| Back button (button 8) | toggles the special workspace named `special` |
| Wheel down | the next workspace on this monitor, empty ones included (`r+1`) |
| Wheel up | the previous one (`r-1`) |

On a touchpad, 90 px of scrolling moves one workspace.

The shell sends these to Hyprland's socket in its Lua dispatch syntax:

```text
hl.dsp.focus({workspace = 3})
hl.dsp.focus({workspace = "r+1"})
hl.dsp.workspace.toggle_special("special")
```

## Holding Super

Holding Super for `bar.autoHide.showWhenPressingSuper.delay` milliseconds (140 by default) switches
every cell to its number. App icons shrink to about 80 % and slide into the bottom-right corner of
their cell, hanging slightly past it, so the number shows beside them. Releasing Super puts
everything back.

This needs **Reveal bar and workspace numbers** (`bar.autoHide.showWhenPressingSuper.enable`, on by
default) and the `workspaceNumber` shortcut on the Super keys, where the shell binds it by
[default](@/docs/shortcuts.md#default-keys). The same hold reveals an [auto-hidden bar](@/docs/bar.md#holding-super).

## Settings

Most switches are on **Appearance → Bar → Workspaces** in the [settings
window](@/docs/settings-appearance.md), stored under `[bar.workspaces]` in
`~/.config/proscenio/config.toml`.

| Setting | Key | Default |
|---|---|---|
| Always show numbers | `alwaysShowNumbers` | `false` |
| Show app icons | `showAppIcons` | `true` |
| Tint app icons | `monochromeIcons` | `true` |
| Nerd Font for workspace numbers | `useNerdFont` | `false` |
| Workspaces shown | `shown` | `5`, from 1 to 30 |
| Number style | `numberMap` | `[]` |
| Show games in the bar, on **Apps → Games** | `showGames` | `false` |

The Super hold delay and its switch live on **Appearance → Bar** under **Holding Super**. A change to
any of these rebuilds the bar.

## How it is drawn

`src/panels/bar/workspaces.rs` draws the whole indicator in one Cairo pass on a single widget, in
this order:

1. the occupancy band: each cell's capsule drawn opaque into a group, then the group painted at 60 %
   opacity, so overlapping capsules do not darken where they meet;
2. the active capsule;
3. the hover capsule;
4. the dots and numbers in their own colors;
5. the dots and numbers again, clipped to the active capsule, in the color that reads on it;
6. the app icons, each clipped to a circle.

For the special workspace, steps 1 to 6 render into an offscreen surface that three box-blur passes
soften, and the result is scaled and darkened under the name pill. The drawing may reach 32 px past
the widget on every side, so the blur is not cut off.

The games cell is drawn around all of that: its circles first, so the hover capsule shows over them,
and its icon last, sharp while the cells are blurred.

The workspace list, the clients, the monitors and the focused window come from
`src/services/hyprland/hyprstate.rs`, which reads them from Hyprland's socket again whenever
Hyprland reports a workspace, window, monitor or focus change or reloads its config.
`src/services/hyprland/games.rs` picks the game windows out of the same clients by their tag.
