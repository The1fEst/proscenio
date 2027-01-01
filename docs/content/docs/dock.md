+++
title = "The dock"
description = "The dock's pinned and running apps, how it hides and comes back, its live window previews and how they are captured, and the settings that shape it."
+++

The dock is a row of app buttons along the bottom edge of every monitor the shell draws on. It is
on by default: turn it off with `dock.enable`, or with **Enable** under **Appearance › Panels ›
Dock** in the [settings](@/docs/settings-appearance.md).

From left to right it holds:

- the pinned apps, then a separator when anything is pinned, then the other apps with open windows;
- the [trash button](#trash), when `dock.showTrash` is on;
- a button that opens the [overview](@/docs/overview.md).

![The dock with five app buttons, a separator and the overview button](/img/screenshots/dock.webp)

## Apps

The list comes from `dock.pinnedApps` and from Hyprland's list of windows:

- Pinned apps come first, in the order of `dock.pinnedApps`, whether they have windows or not.
- Every other window adds its app, grouped by window class. A window whose class matches one of the
  regular expressions in `dock.ignoredAppRegexes` gets no button; the match ignores case.
- Up to three dots under an icon count the app's windows: short bars for one to three windows, small
  squares for more. They take the accent color while one of the app's windows has the focus.
- Hyprland keeps no minimized state, so the dock calls a window minimized while it sits on
  `special:minimized`, or on a `special:minimized-<address>` of its own, and no monitor shows that
  workspace. A window on any other workspace, special or not, is never minimized. Its dot is a 1 px
  outline instead of a filled bar, drawn after the filled ones and keeping the last of the three
  places when there are more windows than places, and its preview card is half transparent. The
  accent color follows the windows that are not minimized. Focusing a minimized window (from the
  button, the context menu or its card) moves it to the active workspace of the focused monitor and
  focuses it, without opening the special workspace. A
  [game](@/docs/workspaces.md#several-games-on-the-games-workspace) goes back to the games workspace
  instead while games have a workspace of their own. Focusing a window on any other hidden special
  workspace shows that workspace.
- A window that asks for attention, through Hyprland's `urgent` event (a Wayland activation request,
  or an XWayland window's `_NET_WM_STATE_DEMANDS_ATTENTION`), gets a dot in the error color. Such
  dots come first, before the accent and outline ones, also for a minimized window, and stay until
  the window is focused or closed. Hyprland does not report a window's urgency again to a shell that
  starts later, so a restart forgets it.
- With `dock.monochromeIcons` on, icons are mostly desaturated and tinted toward the
  accent color.
- `dock.iconSize` sets the icon size, 60 px by default. The buttons and the dock grow with it: a
  button is 15 px wider than its icon, and the dock is 40 px taller.

| On an app button | Does |
|---|---|
| Click | Launches the app when it has no windows; otherwise focuses its windows one after another, those on the dock's monitor before the others, starting from the first each time the pointer comes back to the button |
| Middle-click | Launches another instance |
| Scroll | Changes the volume of the app's sound; see [Volume](#volume) |
| Right-click | Opens the [context menu](#context-menu) |
| Drag | Moves the button; see below |
| Hover | Opens the window previews, when the app has windows |
| Hold a drag from another app over it for 250 ms | Focuses the app's window when it has one, or opens the window previews when it has several |
| Drop files on it | Launches the app with the files |

Dragging a button more than 10 px picks it up, and dropping it writes the order of every button in
front of the separator to `dock.pinnedApps`. Dropping a running app in front of the separator pins
it, and dropping a pinned app behind it unpins it. With nothing pinned there is no separator, and a
drop changes nothing.

A drag from another app, such as files from a file manager, can reach a window on another
workspace: hold it over the app's button, and over a window card when the previews open, until the
window is focused, then drop it in the window. Files dropped on a button go to the app's `Exec` line:
`%F` and `%U` take every file in one launch, `%f` and `%u` launch once per file, and `%f` skips files
that have no local path, launching the app without files when none has one. An `Exec` line without these codes launches the app without the files.
The other codes expand as the Desktop Entry Specification has them: `%i` to `--icon` and the entry's
icon, or to nothing without one, `%c` to its translated name, `%k` to the path of its desktop file,
and `%%` to `%`. `%c`, `%k` and `%%` also expand inside an argument; there the file codes and `%i`
expand to nothing, and everywhere deprecated and unknown codes are dropped with their `%`.

An entry of `dock.pinnedApps` is a window class or a desktop entry ID. Windows join it when their
class equals it, ignoring case. To launch it, the dock looks for the desktop entry `<id>.desktop`,
ignoring case, then for an entry whose `StartupWMClass` is the ID. The app starts in a transient
systemd scope of its own, so it keeps running when the shell restarts.

## Volume

Scrolling over an app button changes the playback volume of the app's streams, with the bar's step: 1%
below 10%, else 2%. A wheel notch is one step, as is 15 px of scrolling on a touchpad. Up is louder and
stops at 100%; a stream already above 100% keeps its level on the way up. Each stream of the app moves
from its own level, and mute does not change.

While you scroll, a plate over the app's icon shows the loudest stream's volume: a speaker symbol,
the percentage and a level bar. It goes away after the
[on-screen display's](@/docs/osd.md) timeout, counted from the last step. When all the app's streams
are muted, the symbol is crossed out and the bar is empty. A running app without a stream shows a
crossed-out speaker and a dash; a pinned app that is not running shows nothing.

A stream belongs to the app whose window is owned by the stream's process or by its nearest parent
process that has a window. A player without a window that runs in a terminal is therefore the
terminal's. Window classes that share one process, such as a browser and its web apps, share its
streams. A stream with no such window is matched by name instead. So is a Flatpak app's PulseAudio
stream, whose process ID means nothing outside the sandbox:

- a Flatpak stream by its app ID, against the window class, the desktop entry ID and
  `StartupWMClass`;
- any other stream by its name, node name, icon name or binary, against those and the desktop
  entry's `Name`, `Icon` and program. Whole names are compared, ignoring case and punctuation.

## Context menu

Right-clicking an app button opens a menu above it. Rules separate its groups, and a group with
nothing in it is left out:

| Group | Holds |
|---|---|
| Windows | One row for each window of the app: its title, or its class when it has none. Clicking the title focuses the window; the close button beside it closes it |
| Launchers | **New window**, when the app has a desktop entry, which launches the app as a click on a button without windows does, then the entry's `[Desktop Action …]` actions, each with its icon. An action without a name or an `Exec` line is left out |
| Pin | **Pin** or **Unpin**, as with a drag across the separator |
| Closing | **Close all windows**, when the app has windows, then **Force quit**, which kills the process of each of those windows without asking, so unsaved work is lost. The shell's own windows are left out of it, and an app with no other windows does not have the row |

Choosing a row closes the menu, and so do Escape and a click anywhere outside it. The dock stays
shown while the menu is open, and the window previews close when it opens.

## Trash

With `dock.showTrash` on, a trash button follows the apps. Its icon is the theme's `user-trash` while
the trash is empty and `user-trash-full` otherwise. The count comes from the number of items in
`$XDG_DATA_HOME/Trash/files` (`~/.local/share/Trash/files` by default), which a file monitor watches,
so the icon changes as soon as an item is trashed or restored. Trash folders on other volumes are not
counted.

| On the trash button | Does |
|---|---|
| Click | Opens `trash:///` in the default file manager, the app that handles `inode/directory` |
| Right-click | Opens a menu with **Open** and **Empty trash**; the second is dimmed while the trash is empty |
| Drop files on it | Moves the files to the trash |

**Empty trash** asks first, in a dialog on the focused monitor. Confirming deletes everything in
`Trash/files` and `Trash/info`, and the `Trash/directorysizes` file, for good; **Cancel**, Escape and a
click outside the dialog delete nothing.

## Showing and hiding

The dock is shown while any of these is true:

- it is pinned;
- the pointer, or a drag from another app, is over it, with `dock.hoverToReveal` on (the default);
- a window preview is open;
- its monitor shows no window: none is on the monitor's active workspace or on the special workspace
  shown there;
- a window listed in it asked for attention less than 2 s ago and was still unfocused 150 ms after
  asking, which a window that Hyprland focuses at once (`misc:focus_on_activate`) never is.

Otherwise, it slides off the bottom edge. With hover to reveal on, a strip `dock.hoverRegionHeight`
pixels tall (2 by default) and as wide as the dock stays at the edge, and moving the pointer or a
drag onto it brings the dock back. With hover to reveal off, a hidden dock leaves nothing behind.

`dock.pinnedOnStartup` pins the dock on every monitor, and changing it also pins or unpins the
running dock. While pinned, the dock reserves its height, so tiled windows end above it.

The dock hides while a fullscreen window covers its monitor. Under a
fullscreen window a pinned dock keeps its space reserved, so the windows behind do not resize.

## Showing the bar and the dock

Ctrl + Escape (`proscenio:barAndDockToggle`) shows the [bar](@/docs/bar.md) and the dock of the
focused monitor, also over a fullscreen window, while either is hidden automatically, and while the
bar is closed. With `dock.enable` off only the bar shows. The windows behind keep their size. A dock
under a bar at the bottom edge moves up by the bar's height.

The shell takes the keyboard and pointer meanwhile. The bar and the dock go back to what the rules
above and the [bar's](@/docs/bar.md) give on:

- Ctrl + Escape again, or Escape;
- a click outside the bar and the dock, or anything else that takes the focus away, such as opening a
  panel from the bar;
- an action of the dock that focuses or launches something: a click on an app button, a window row,
  a preview card, **New window**, a desktop action, the overview button or the trash.

**Force quit**, **Close all windows**, the close button of a window and **Pin** leave them shown, and
so does an open menu, preview or trash question.

## Window previews

![The preview card of a file manager window above its dock button](/img/screenshots/dock-preview.webp)

Hovering the button of an app with windows for 100 ms opens a popup above it with a card for each
window: the window's title, a close button and a live picture of the window fitted into 300 × 200.
The popup stays open while the pointer is on the button or on the popup, and fades out when it
leaves both.

| On a card | Does |
|---|---|
| Click | Focuses the window |
| Middle-click | Closes the window |
| Close button | Closes the window |

The popup waits until every card has its first picture. A window whose capture fails three times
gets a card without a picture, so it never holds the popup back. After the first picture, each card
asks for the window's next frame, at the rate described under
[How windows are captured](#how-windows-are-captured). After three failed captures in a row, a card
tries again only every second. Capturing stops when the popup has faded out.

## How windows are captured

`src/platform/wayland/capture.rs` captures windows for the previews, for the
[overview](@/docs/overview.md)'s workspace grid and for the [game picker](@/docs/workspaces.md#the-game-picker).
It asks Hyprland for one window at a time through `hyprland-toplevel-export-v1`, without the cursor.
The previews, the overview and the picker share one capturer, set up the first time one of them
needs a window and kept until the shell exits; stopping one of them drops only its own requests.

**On the GPU**, when it can. When the capturer starts, it reads the compositor's default dmabuf
feedback (`linux-dmabuf-v1`) and keeps the format and modifier pairs that Hyprland offers, that GTK
can import and that Vulkan can sample on the compositor's render node. For each frame it allocates a
GBM buffer with one of them, Hyprland copies the window into it, GTK imports it as a dmabuf texture,
and the window's own renderer scales it down to the picture's size with trilinear filtering. Only
the small texture is kept; the full-size buffer is released at once.

**Over `wl_shm`** otherwise: when no pair qualifies, when no GBM device opens, or once the GPU path
has failed (two failed copies of the same window with no successful GPU copy in between, a rejected
buffer or a failed import). A single failed copy does not count, since Hyprland also fails a copy
when the window closes or resizes during it. The frame is copied into shared memory and shrunk on
the CPU by averaging. Once fallen back, the capturer stays on `wl_shm` until the overview or
the picker opens or a dock preview is set up, which gives the GPU path another try.

**A window with no positive size gets no capture.** Hyprland reports a negative width or height as a
huge unsigned number; such a frame gets no buffer at all, and its capture counts as failed.

**A window that no longer exists gets no capture either.** Hyprland 0.57.2 ignores a request for
such a window, so the capturer sends a `wl_display.sync` after every request. When the answer to
that arrives before any event of the frame, the capture counts as failed, and the frame is dropped
without a `destroy` request, which Hyprland would treat as a fatal protocol error.

**A stopped request** is released at once unless an answer is still due: the first event of its
frame, or the result of its buffer import. Then it stays until that answer or, for a missing window,
the one to the sync arrives, and nothing more is copied for it.

**The rate** is the same for the previews, the overview and the picker. The first frame of a picture
is taken at once, and Hyprland copies it without waiting. Every later request is answered when
Hyprland next presents a frame on the window's monitor. The capturer sends requests for one window
at fixed intervals of a thirtieth of a second. A late timer does not push the following requests
back.

## Settings

Every setting applies at once.

| Key in `config.toml` | Default | Setting under Appearance › Panels › Dock |
|---|---|---|
| `dock.enable` | `true` | Enable |
| `dock.hoverToReveal` | `true` | Hover to reveal |
| `dock.pinnedOnStartup` | `false` | Pinned on startup |
| `dock.hoverRegionHeight` | `2` | Hover region height (px) |
| `dock.monochromeIcons` | `false` | Tint app icons |
| `dock.iconSize` | `60` | Icon size (px) |
| `dock.showTrash` | `false` | Show trash |
| `dock.pinnedApps` | `org.kde.dolphin`, `brave-origin`, `kitty`; an empty list pins nothing | arranged in the dock by dragging |
| `dock.ignoredAppRegexes` | none | Ignored apps |

```toml
[dock]
enable = true
pinnedApps = ["firefox", "kitty"]
ignoredAppRegexes = ["^steam_app_.*"]
```

## Surfaces

The dock is drawn on the `top` layer, and on the `overlay` layer while
[Ctrl + Escape](#showing-the-bar-and-the-dock) shows it over a fullscreen window. Its layer
namespaces, for Hyprland layer rules:

| Namespace | Surface |
|---|---|
| `proscenio:dock` | The dock itself; unmapped once it has slid out |
| `proscenio:dockTrigger` | The hover strip, painted at alpha 1/255 so that it maps and takes the pointer; it stays mapped under a shown dock, because GTK ignores the first drag entering a surface mapped again |
| `proscenio:dockReserve` | An invisible surface that keeps a pinned dock's space under a fullscreen window |

The code is in `src/panels/dock/`. `mod.rs` holds the dock window, `buttons.rs` the app buttons,
`taskbar.rs` the grouping of windows into apps, `volume.rs` the scroll over an app's button,
`volumeindicator.rs` the volume plate over its icon, `arrangement.rs` the drag to reorder, `preview.rs`
the previews, `menuitems.rs` the rows of the context menus, `contextmenu.rs` their popup, `trashbutton.rs` the trash
button and `trashdialog.rs` its confirmation. `src/platform/system/trash.rs` counts, watches and empties
the trash.
`src/services/media/appvolume.rs` matches streams to apps and changes their volume.
