+++
title = "Title bars"
description = "The proscenio_hyprland plugin that draws a Material 3 title bar on floating or all windows that ask for one, its buttons, the fullscreen toggle, installing and updating it through hyprpm from the settings, every option and the rules that turn a bar on or off."
+++

`proscenio_hyprland` is a Hyprland plugin that draws a title bar above a window that asks for one: a
bar in the Material 3 palette with the window's title and three buttons. It also adds the
[fullscreen toggle](#fullscreen-toggle). It lives in `plugin/` and is built and loaded by `hyprpm`,
apart from the shell.

![A title bar with the pointer on its close button](/img/screenshots/title-bars.webp)

## Which windows get a bar

A window gets a bar when bars are enabled, it is placed where bars are shown, has its `decorate` rule
on and asks for a bar. With `bars:enabled` off, no window gets a bar, whatever its rules, no bar
height is reserved, and the [fullscreen toggle](#fullscreen-toggle) keeps working. The
`bars:behavior` option sets the placement:

| `bars:behavior` | Windows that can get a bar |
|---|---|
| `float` (default) | Floating windows |
| `all` | Floating and tiled windows |

Any other value is a config error and leaves the option at `float`.

A config reload applies the option to the open windows, and a window that floats or tiles is checked
again at once. Hyprland tells
every client that the compositor draws the frame and keeps what each client requested; the plugin
reads those requests.

| Window | Request | Bar |
|---|---|---|
| Wayland, with an `xdg-decoration` object | Server side, or no mode set | Yes |
| Wayland, with an `xdg-decoration` object | Client side | No |
| Wayland, with an `org_kde_kwin_server_decoration` object | Server | Yes |
| Wayland, with an `org_kde_kwin_server_decoration` object | Client, or none | No |
| Wayland, with neither object | The window draws its own frame | No |
| X11 | Not read | Yes |
| X11 that overrides redirection (menus and tooltips) | Not read | No |

A window with both objects gets a bar when either one asks for it.

A Wayland window whose process has `libgtk-3.so` or `libgtk-4.so` mapped counts as a GTK window;
libadwaita apps are GTK 4 apps. The plugin reads `/proc/<pid>/maps` once, when the window maps, and
a window whose entry it cannot read is not a GTK window. A Flatpak app's window carries the pid of
the app's own process, so it is read the same way. While `bars:behavior` is `float`, a floating GTK
window gets a bar whatever it asks for, including one that draws its own header bar. While
`bars:behavior` is `all`, a GTK window follows its request as any other window does, so a GTK window
with a header bar gets no bar there. X11 windows are not checked. The plugin reads the requests
when the window maps and whenever Hyprland updates the window's rules, such as on a change of focus
or title.

The plugin has built-in rules for a few windows, matched on the class and title Hyprland's window
rules see:

| Window | Built-in result |
|---|---|
| Empty class and empty title | No bar |
| Class `dev.fEst.Proscenio`, the shell's own windows | No bar |
| Class `steam` | No bar |
| Class starting with `hyprland-`, such as `hyprland-dialog` | A bar, as with `force_bar` |
| A floating GTK window while `bars:behavior` is `float` | A bar, as with `force_bar` |

Two window rule effects change the result:

| Effect | Result when set to a true value |
|---|---|
| `proscenio_hyprland:no_bar` | No bar |
| `proscenio_hyprland:force_bar` | A bar on a window that did not ask for one or that a built-in rule leaves without one |

`no_bar` wins over `force_bar` and over every built-in rule, and `force_bar` wins over a built-in
no bar. Every window while `bars:enabled` is off, a tiled window while `bars:behavior` is `float`, a
window with the `decorate` rule off, a window while it is pinned and a window that overrides
redirection get no bar with any of them.

```lua
hl.window_rule({ match = { class = "^(steam)$" }, ["proscenio_hyprland:force_bar"] = true })
hl.window_rule({ match = { class = "^(hyprland-dialog)$" }, ["proscenio_hyprland:no_bar"] = true })
```

### Listing the windows with a bar

The plugin adds the `hyprctl` command `proscenio_hyprland`. `hyprctl proscenio_hyprland bars`
replies with a JSON array of the addresses of the mapped windows that show a bar, in the form
`hyprctl clients` uses. A fullscreen window is not among them, since its bar is not drawn. Any other
argument, or none, gets `usage: hyprctl proscenio_hyprland bars`.

```bash
$ hyprctl proscenio_hyprland bars
["0x55d0c8a1b2e0","0x55d0c8f03a10"]
```

## The bar

The bar sits on the top edge of the window and adds its height (`bars:height`) to the window's
extents. A floating window keeps its size and the bar sits above it. A tiled window's tile keeps its
place, gaps and border, and the bar takes its height from the top of the window inside it, in every
tiled layout. The title fills the space the buttons leave.

### Buttons

Each button is a 22 px circle, 2 px from the next one and 13 px from the bar's edge. The order
depends on `bars:button_side`:

| `bars:button_side` | Order from the left |
|---|---|
| `right` (default) | Minimize, Maximize, Close |
| `left` | Close, Minimize, Maximize |

A button that does not fit in a narrow bar is left out, last one first.

| Button | Icon | Action |
|---|---|---|
| Close | Cross | Closes the window |
| Minimize | Chevron pointing down | Moves the window to `special:minimized` without showing that workspace |
| Maximize | Chevron pointing up, or a diamond while the window is maximized | On a floating window or a maximized one, toggles Hyprland's maximized state; on any other tiled window, switches the window's workspace to `monocle` and back with the [fullscreen toggle](#fullscreen-toggle) |

A tiled window also counts as maximized while its workspace's tiled layout is `monocle`.

Hyprland has no minimized state. The [dock](@/docs/dock.md) shows a window on `special:minimized` as
minimized, and focusing it there moves it back to the active workspace.

### States

The bar uses `bars:color` and the title `bars:title_color` on a focused window, and
`bars:inactive_color` and `bars:inactive_title_color` on an unfocused one. The buttons follow KDE
Breeze and take their colors from these two: below, the title color and the bar color are the ones for
the window's focus.

- **Idle:** no circle; the icon is drawn in the title color.
- **Pointer over a button:** a circle in the title color shows behind the icon, and the icon turns to
  the bar color. The Close circle is `bars:close_color` mixed 25 % toward the title color on a focused window,
  and `bars:close_color` itself on an unfocused one.
- **Pressed:** the circle is the bar color mixed 30 % toward the title color, and the Close circle is
  `bars:close_color` mixed halfway toward the bar color. The icon stays in the bar color. A button
  fires on release, only while the pointer is still on the button it was pressed on.

The circle and the icon color fade in and out, and so do the colors on a focus change. A window with
the `no_anim` rule changes at once.

The icons are drawn on an 18-unit grid that the circle fills, in KDE Breeze's shapes:

| Icon | Strokes |
|---|---|
| Close | (5,5)–(13,13) and (13,5)–(5,13) |
| Minimize | (4,7), (9,12), (14,7) |
| Maximize | (4,11), (9,6), (14,11) |
| Restore | the closed diamond (4,9), (9,4), (14,9), (9,14) |

The strokes are one unit wide, and 1.5 units wide while the icon is drawn over the circle, and never
thinner than 1 device pixel. They have round caps, mitered joins on the chevrons and round joins on
the diamond. The circle and the icons are drawn at the circle's size in device pixels, and the circle
is anti-aliased like the icons.

### Pointer

- A left press on the bar focuses and raises the window. Presses with a modifier held pass through
  to the window.
- Pressing and moving the pointer more than 4 px starts a drag that moves the window. Dragging a
  maximized floating window restores it first and keeps it under the pointer.
- Dragging a tiled window works as a `SUPER` drag does: the window floats at a smaller size while it
  moves, with the bar under the pointer at the point it was grabbed, and tiles again where it is
  dropped.
- Two left clicks within 400 ms on the bar, away from the buttons, do what Maximize does.
- The bar does not react while the window is fullscreen.

### Fullscreen toggle

The plugin adds the Lua function `hl.plugin.proscenio_hyprland.toggle_fullscreen(workspace)`. It switches a
workspace between its tiled layout and Hyprland's `monocle` layout, in which every tiled window fills
the workspace and only the focused one shows. `workspace` is a workspace object or selector, such as
`3` or `"special:magic"`; without it, the function takes the special workspace open on the focused
monitor, or else that monitor's active workspace.

When the focused window is floating and on that workspace, the function stretches that window instead, over
the work area between the reserved areas and the floating gaps, and a second call puts it back at the
size and position it had before. This is Hyprland's maximized state, the one the Maximize button sets
on a floating window. The focused window decides: with a tiled window in focus, the call toggles `monocle`, also while another floating window is stretched. The workspace layout stays as it is.

The plugin keeps one workspace rule with `layout = "monocle"` per workspace it toggled, apart from the
rules of the config. The first toggle of a workspace adds the rule, on unless the workspace is in
`monocle` already, and every later toggle turns it on or off. The toggle cannot leave a `monocle`
layout that the config itself sets. A config reload drops the rules, so every workspace goes back to
the layout its config gives it, and unloading the plugin turns them off.

Leaving `monocle` through the toggle puts the tiled windows back where they were before it:

| Layout | Restored |
|---|---|
| `dwindle` | The split tree: which windows share each split, its direction and ratio |
| `master` | The order of the windows, which ones are masters, the master size and each window's size share |
| `scrolling` | The columns in order, the windows in each column, column widths and window heights |

A window closed during `monocle` leaves the arrangement: in `dwindle` its sibling takes the space of
their split, in `master` the first window left becomes the master when no master is left, and in
`scrolling` the rest of its column share its height. A window opened during `monocle` comes after
the others: in `dwindle` it splits the last window, in `master` it joins the end of the stack, and in
`scrolling` it gets a column of the default width at the end. After a config reload, or when the
layout differs from the one before `monocle`, the layout arranges the windows itself.

`hl.plugin.proscenio_hyprland` exists only while the plugin is loaded, so a bind can fall back to a
toggle of its own:

```lua
hl.bind("SUPER + F", function()
    if hl.plugin and hl.plugin.proscenio_hyprland then
        hl.plugin.proscenio_hyprland.toggle_fullscreen()
    else
        my_fullscreen_toggle()
    end
end)
```

From a shell, `hyprctl eval 'hl.plugin.proscenio_hyprland.toggle_fullscreen()'` toggles the active
workspace.

### GTK window buttons

GTK apps read the buttons of their own header bar from `button-layout` in
`org.gnome.desktop.wm.preferences`. The shell sets it when it starts, whenever **Title bars**,
**Show on** or **Button side** changes in the [settings](@/docs/settings-appearance.md#windows), and when a
[root session](#the-root-session) ends:

| Title bars | `button-layout` |
|---|---|
| `bars:enabled` on, `bars:behavior` is `float` | `:`, no buttons, since floating GTK windows get a bar and GTK cannot show buttons on tiled windows alone |
| `bars:enabled` on, `bars:behavior` is `all`, buttons on the right | `appmenu:minimize,maximize,close` |
| `bars:enabled` on, `bars:behavior` is `all`, buttons on the left | `close,minimize,maximize:appmenu` |
| `bars:enabled` off | `:`, no buttons |
| The plugin not enabled in `hyprpm`, `bars:enabled` not off | The value for `all`, on the button side set |

With `bars:behavior` at `float`, a tiled GTK window with its own header bar has no buttons.

## Installing

The plugin is built against the headers of the running Hyprland, so `hyprpm` builds and loads it.
The shell's package depends on `hyprpm`, which brings `cmake`, `cpio`, `meson`, `glaze`,
`hyprwayland-scanner` and the Hyprland headers' other build needs, on `git`, which fetches the
plugin and the Hyprland source, and on `gcc`, `make` and `pkgconf`, which build both.

The [installer](@/docs/installer.md#the-desktop) runs `hyprpm update`, `hyprpm add` and `hyprpm enable`
as the **Install** button below does, so a new installation starts with the plugin enabled. On other
systems the button installs it.

Until `proscenio_hyprland` is enabled in `hyprpm`, **Appearance › Windows › Title bars** in the
[settings](@/docs/settings-appearance.md#windows) shows **Title bars and the fullscreen toggle come from the
proscenio_hyprland Hyprland plugin, which is not enabled in hyprpm. Install builds and enables it.**
in place of its options. Once it is enabled, the subsection shows the options. In both states it ends
with a **Hyprland plugin** row, **Not installed** or **Enabled**, that opens
[Settings › System › Updates](@/docs/settings-system.md#updates). Its **Hyprland plugin** section holds the
plugin's card, the same notice until the plugin is enabled, and in the section's header an
**Install** button until the plugin is enabled and an **Update** button after.

| Button | Commands, in one [root session](#the-root-session) |
|---|---|
| Install | `hyprpm update`; then `hyprpm add https://github.com/The1fEst/proscenio`, unless the `state.toml` of a repository under `/var/cache/hyprpm/<user>/` has this `url` under `[repository]`; then `hyprpm enable proscenio_hyprland` |
| Update | `hyprpm update` |

`hyprpm update` builds the Hyprland headers when they do not match the installed Hyprland, fetches
every repository, rebuilds the ones with new commits and loads the enabled plugins. `hyprpm add`
builds the plugins of the repository and adds them disabled, and `hyprpm enable` enables
`proscenio_hyprland` and loads it. `hyprpm update` exits with an error whenever a repository fails
to update or a plugin waits for the next login, so the commands after it run either way; any other
command that exits with an error ends the session, and the commands after it do not run. When the
session ends, the shell checks the result and loads the plugin as after a
[rebuild](#rebuilding-after-a-hyprland-update).

Both buttons are disabled while a session or a rebuild check runs, and only one runs at a time.
Under the plugin's name, the card shows **Installing the Hyprland plugin** or **Rebuilding the
Hyprland plugin** until the session starts, then each `hyprpm` command as it starts and its last output line,
at most twice a second, and at the end the outcome: the success summary,
the login message, or the failure's reason in the error color. A wavy progress bar under the card
fills while a session or a rebuild runs: with each finished `hyprpm` command and, inside `hyprpm update`,
with the stages it prints (headers, clone, build, install, load state); it is full when the session succeeds. The card shows the automatic rebuild
the same way. When a session leaves `proscenio_hyprland` enabled, the section and the Windows subsection switch to the
options and **Update**, and back when it is no longer enabled.

The repository's `hyprpm.toml` names the plugin and its build command, `make -C plugin`, which needs
`pkg-config` entries for `pixman-1`, `libdrm`, `hyprland`, `libinput`, `libudev`, `wayland-server`,
`xkbcommon` and `pangocairo`.

### Rebuilding after a Hyprland update

`hyprpm` refuses a plugin built against other headers, so the plugin has to be rebuilt after every
update of Hyprland or of the libraries in its ABI. The shell checks this when it starts and after
every system update from [Updates](@/docs/settings-system.md#updates) that succeeds, if the `state.toml`
of a repository under `/var/cache/hyprpm/<user>/` has `proscenio_hyprland` enabled. The built hash is
`hash` under `[state]` in `/var/cache/hyprpm/<user>/state.toml`, and counts as missing while
`proscenio_hyprland` is marked `failed`; the installed one is `abiHash` of `Hyprland --version-json`,
the running one `abiHash` of `hyprctl version -j`.

| Check | Result |
|---|---|
| The plugin is not loaded and the built hash equals the running one | `hyprpm reload` |
| The built hash differs from the installed one | `hyprpm update`, the first time in the session for this installed hash; the failure notification below after that |
| The built hash equals the installed one, the plugin is not loaded, and the running hash is unknown | `hyprpm reload` |
| Anything else | Nothing |

The check needs neither a password nor the network. A rebuild runs `hyprpm update` in a
[root session](#the-root-session), as the **Update** button does. A check asked for while a session
runs follows it.

When the session ends:

| Result | What follows |
|---|---|
| The session ran all of its commands, the last one did not exit with an error, `proscenio_hyprland` is enabled, `state.toml` has the installed `abiHash`, the same Hyprland runs | `hyprpm reload`, `hyprctl dismissnotify`, and the card shows **Hyprland plugin installed** or **Hyprland plugin rebuilt** |
| The session started, `proscenio_hyprland` is enabled, `state.toml` has the installed `abiHash`, an older Hyprland runs, whatever the commands' exit codes | `hyprctl dismissnotify`, and the card shows **Hyprland was updated. The plugin comes back after you log in again.** |
| Anything else | **Could not install the Hyprland plugin** or **Could not rebuild the Hyprland plugin**, with **Try again from Settings → System → Updates.** below the reason: the session's last error, **The authentication was canceled or failed.** when the session never started, **A rebuild needs pkexec, … and XDG_RUNTIME_DIR set to …** when it could not start, or else the last output line |

`hyprpm update` builds against the installed Hyprland, `Hyprland --version-json`, while the session
keeps the Hyprland it started with, so after a system update the rebuilt plugin loads at the next
login. The failure notification of a rebuild shows once per installed hash in a session; that of a
button every time.

### The root session

A session asks for the password once, in the shell's [polkit prompt](@/docs/polkit.md) for the action
`dev.fEst.Proscenio.hyprpm`, with the message "Authentication is required to install or update the
Hyprland plugin": `pkexec /usr/lib/proscenio/proscenio-packages hyprpm` opens a root
session that lasts for all of its `hyprpm` commands. Each one runs as the user, one after another,
with `PATH` set to `~/.cache/proscenio/hyprpm-tools` alone. That directory is made again before
each session, with a symbolic link to every program in `/usr/bin` except `sudo`, `doas` and `run0`
and a link named `run0` to `proscenio-packages`, and removed when the session ends, with or
without success. `hyprpm` takes the first of `sudo`, `doas` and `run0` it
finds in `PATH`, so each step it runs as root goes to `proscenio-packages`, which passes it to the
session over the same token-guarded abstract socket a system update uses: the session takes it only
from a process of the same user whose parent is one of the session's `hyprpm` commands, with the
session's random token, and closes the socket when the session ends. `hyprpm` runs a plugin's build
step through `/bin/sh -c`, a child of its own with the token in its environment, so a step that runs
`run0` itself in that shell can ask for the same root steps, and only for those in the table below;
a process the build starts below that shell is refused. Without `pkexec` or `proscenio-packages`,
or with `XDG_RUNTIME_DIR` other than `/run/user/<uid>`, no session starts.

The session runs only the root steps of `hyprpm update`, which include every root step of
`hyprpm add` and `hyprpm enable`, with `<user>` the name of the account that opened it and `<uid>`
its uid, and refuses every other command:

| Step from `hyprpm` | What the session does |
|---|---|
| `echo hyprland` | Nothing |
| `mkdir -p -m 755` `/var/cache/hyprpm`, `/var/cache/hyprpm/<user>`, `…/<user>/headersRoot` or `…/<user>/<repository>` | Creates the missing directories, mode 755, refusing a path through a symbolic link |
| `rm -fr /var/cache/hyprpm/<user>/<repository>` | Removes that directory; refuses a file there |
| `install -m644 -o 0 -g 0 /run/user/<uid>/hyprpm/.temp-state` to `…/<user>/state.toml` or `…/<user>/<repository>/state.toml` | Writes the file, mode 644 |
| `install -m0755 -o 0 -g 0 /run/user/<uid>/hyprpm/<user>/…` to `…/<user>/<repository>/<name>.so` | Writes the file, mode 755 |
| `/bin/sh -c` with hyprpm's exact `make -C '…/hyprland-<user>' installheaders && chmod … && find …` | Runs `make installheaders` as the user into `/run/user/<uid>/hyprpm/hyprland-<user>/proscenio-headers`, then copies `include/hyprland/` and `share/pkgconfig/hyprland.pc` from there into `…/<user>/headersRoot`, files 644 and directories 755 |

A repository name is letters, digits, `.`, `_` and `-`, not starting with `.`, and neither
`headersRoot` nor `state.toml`. Every file the
session copies is read by `proscenio-packages export` running as the user, so a symbolic link in the
user's directories reaches only what the user can read; the session refuses entries that are not
regular files or directories. `make installheaders` does not copy `hyprland.pc` to
`/usr/share/pkgconfig` in this way. The session reads at most 64 MiB from a file or the headers'
stage and passes on the first 4 MiB of `make`'s output. It accepts the stage only when every entry
sits in a directory the stage also lists, writes it into `…/<user>/headersRoot/.proscenio-new`, and
only when that succeeds replaces `include/hyprland` and `share/pkgconfig/hyprland.pc` with it.

## Options

Every option lives under `plugin:proscenio_hyprland:bars:`.

| Option | Type | Default | Sets |
|---|---|---|---|
| `enabled` | bool | `true` | Whether any window gets a bar; off beats `force_bar` and the built-in rules |
| `behavior` | string | `float` | `float` or `all`, the [windows that can get a bar](#which-windows-get-a-bar) |
| `height` | int | 40 | The bar's height in px, at least 1 |
| `color` | color | `#211F26` | The bar on a focused window |
| `inactive_color` | color | `#211F26` | The bar on an unfocused window |
| `title_color` | color | `#E6E0E9` | The title on a focused window |
| `inactive_title_color` | color | `#CAC4D0` | The title on an unfocused window |
| `title_font` | string | `Google Sans` | The title's font family |
| `title_size` | int | 14 | The title's font size, at least 1 |
| `title_weight` | font weight | 500 | The title's weight, a number from 100 to 1000 or a name such as `bold` |
| `button_side` | string | `right` | `right` or `left` |
| `close_color` | color | `#F2B8B5` | The Close circle under the pointer, from which the pressed one is mixed |

The [region selector](@/docs/region-selector.md#picking-a-window) reads `bars:height` and the
[window list](#listing-the-windows-with-a-bar) to take a window together with its bar. **Appearance › Windows › Title bars** in the
[settings](@/docs/settings-appearance.md#windows) sets `bars:enabled`, `bars:behavior` and `bars:button_side`.

### Setting them

Hyprland raises a config error for an option of a plugin that is not loaded, and `hyprpm` loads the
plugin after the config's first pass, then reads the config again. A line that sets a
`proscenio_hyprland` option therefore checks the loaded plugins first:

```lua
for _, plugin in ipairs(hl.get_loaded_plugins()) do
    if plugin.name == "proscenio_hyprland" then
        hl.config({ plugin = { proscenio_hyprland = { bars = { height = 36, button_side = "left" } } } })
    end
end
```

### The bar's colors {#the-bars-colors}

A [color run](@/docs/colors.md#gtk-and-qt) sets every color option from the palette the shell computes from
the source color in `color.txt`, the scheme type and the current mode:

| Options | Role |
|---|---|
| `bars:color`, `bars:inactive_color` | The `BackgroundNormal` of `Colors:Header` in the Qt scheme with `appearance.wallpaperTheming.enableQtApps` on, so that a bar and a Qt app's toolbar have one color; `surface_container` with it off |
| `bars:title_color` | `on_surface` |
| `bars:inactive_title_color` | `on_surface_variant` |
| `bars:close_color` | `error` |

The options go in [one guarded line](@/docs/hyprland.md#title-bar-colors) in `settings/appearance.lua`, which
overrides what the Hyprland config set before it. The shell also writes the line when it starts, from
`color.txt` and the scheme type in `scheme.txt`, so that the bars match the palette before the next
color run. A run or a start that changes the line reloads Hyprland. With
`appearance.wallpaperTheming.enableAppsAndShell` off, the shell does not write the line at start.
