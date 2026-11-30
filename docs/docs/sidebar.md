---
title: The sidebar
sidebar_label: Sidebar
description: The panel on the right edge of the screen — how it opens and closes, the system button row, the brightness, keyboard brightness, volume and microphone sliders, and the notification list it ends with.
---

# The sidebar

The sidebar is a full-height panel on the right edge of the screen. From top to bottom it holds a
row of system buttons, an optional group of sliders, a row of update buttons while there is
something to update, the [quick toggles](quick-toggles.md), and the [notification](notifications.md)
list, which takes whatever height is left.

![The sidebar with its quick toggles and three notifications, in light mode](/img/screenshots/sidebar-light.webp)

## Opening and closing

Every monitor the shell runs on has a sidebar of its own.

| To open or close it | Acts on |
|---|---|
| Click the right side of the [bar](bar.md), away from its buttons | that monitor |
| Click or hover a [screen corner](screen-corners.md) set up to open it | that monitor |
| `proscenio ipc call sidebarRight toggle`, or `open`, `close` | Hyprland's focused monitor |
| The global shortcuts `sidebarRightToggle`, `sidebarRightOpen`, `sidebarRightClose` | Hyprland's focused monitor |

[IPC](ipc.md) and [Shortcuts](shortcuts.md) show how to call and bind these.

The sidebar closes on:

- **Escape.** With a [dialog](quick-toggles.md) open, the first Escape closes the dialog and the
  second the sidebar.
- **A click outside it**, on a window, the bar or the wallpaper. This is Hyprland's
  `hyprland-focus-grab-v1`; the [on-screen keyboard](on-screen-keyboard.md) is the one surface that
  does not count as outside, so it can type into the sidebar.
- **Anything in it that hands off elsewhere**: the settings button, the tiles that open a settings
  page or another program, screen snip and the color picker.

Closing also removes an open dialog and ends the quick toggles' edit mode. The content is built
once and kept; about a second after the sidebar closes, its window gives back its surface and
buffers.

While a sidebar is open, notifications do not pop up, and opening one marks them all as read. See
[Notifications](notifications.md).

With `background.parallax.enableSidebar` on, the default, a wallpaper wider than the screen pans a
little to the side while the sidebar is open. See [Background](background.md).

## The window

| Property | Value |
|---|---|
| Layer | top |
| Namespace | `proscenio:sidebarRight`, for Hyprland layer rules |
| Anchors | top, right and bottom |
| Width | 460 px: the panel, 5 px of gap above, below and to the right, and 10 px on the left for its shadow |
| Exclusive zone | none of its own; it keeps clear of the bar's, so it starts below a top bar |
| Keyboard focus | on demand |

## The system button row

On the left, the uptime pill: the distribution's logo, chosen by `ID` in `/etc/os-release` (a
generic Linux logo for one it does not know), and the time since boot from `/proc/uptime`, as in
`Up 2d, 3h, 14m`. It refreshes on the shell's polling interval, `resources.updateInterval`
(3000 ms by default).

On the right, four buttons:

| Icon | Tooltip | Does |
|---|---|---|
| `edit` | Edit quick toggles | turns the quick toggles' [edit mode](quick-toggles.md) on and off; shown only with the `android` toggle style |
| `restart_alt` | Reload Hyprland & proscenio | runs `hyprctl reload`, then replaces the running proscenio with a fresh start of the same binary and arguments |
| `settings` | Settings | closes the sidebar and opens the [settings window](settings.md) |
| `power_settings_new` | Session | opens the [session screen](session-screen.md) |

## Quick sliders

A group of up to four sliders under the system row. It is off by default and appears only when it
is enabled and at least one slider is picked:

```toml
[sidebar.quickSliders]
enable = true          # default false
showBrightness = true  # default true
showVolume = true      # default true
showMic = false        # default false
```

The same switches are under **Appearance › Panels › Sidebars › Sliders** in the settings window;
see [Appearance settings](settings-appearance.md).

While a slider's handle is held, a tooltip over it shows the value. A value changed elsewhere, by a
key or another panel, moves the slider too.

### Brightness

One slider drives two controls of the monitor the sidebar is on:

| Part of the slider | Controls |
|---|---|
| Upper 70 % | the backlight, 0 to 100 %: `ddcutil` (DDC/CI) for an external monitor, the backlight device in `/sys/class/backlight` for any other screen |
| Lower 30 % | the gamma, 25 to 100 %, through the screen's color matrix (see [Night light](settings-displays.md#night-light)) |

Of several backlight devices, the shell takes the first by type, `firmware`, then `platform`, then
`raw`, and then by name. It reads `actual_brightness`, or `brightness` where that is missing, and
writes through logind's `SetBrightness` on its own session, so it needs no root. A change made outside
the shell, by brightness keys the firmware handles or by another program, reaches the slider and the
[on-screen display](osd.md) through the device's udev change event.

Dragging into the lower part turns the backlight down to zero and dims further with gamma; dragging
back up sets gamma to 100 % again. A `wb_twilight` icon marks the split. The tooltip shows the
backlight percentage, or `Gamma` and its percentage in the lower part. When gamma is below 100 %
while the backlight is above zero, as the night light dialog's two sliders can leave it, the handle
shows the gamma and a dot on the track marks the backlight level.

### Keyboard brightness

On a machine with a keyboard backlight, a second slider with the `backlight_high` icon follows the
brightness slider and shows with it under `showBrightness`. It sets the LED in `/sys/class/leds`
whose name ends in `:kbd_backlight`, the first by name, from off to its `max_brightness`, through
logind's `SetBrightness` as well. The LED sends no udev event when its level changes, so the shell
reads `brightness` again on every tick of the background loop, every `resources.updateInterval`
milliseconds (3000 by default), and a change made outside the shell reaches the slider and the
[on-screen display](osd.md) on the next tick.

### Volume and microphone

The volume of the default output and of the default input, 0 to 100 %. Muting is on the
[quick toggles](quick-toggles.md).

## Updates

Under the sliders, a row of two wide buttons appears while the shell or the registered dotfiles are
behind their repository or enough packages wait. When dotfiles are
[registered](settings-system.md#registering-dotfiles), the row has a third button and the three
share its width. The bar shows the `deployed_code_update` indicator at the same time (see
[Indicators](bar.md#indicators)).

| Button | Status |
|---|---|
| Shell update | how many commits `main` of `The1fEst/proscenio` has that the running build lacks, or **Up to date** |
| System update | how many packages can be upgraded, **Could not check for updates** when the last check failed and found nothing, or **Up to date** |
| the registration's `name` | how many commits the dotfiles' upstream branch has after the installed commit, **No upstream branch**, **Could not check for updates**, or **Up to date** |

A button with nothing to update is dimmed. While any update runs, every button reads **Updating…**
and is dimmed. The System update button turns the primary color from
`updates.stronglyAdviseUpdateThreshold` packages (200). Clicking a button closes the sidebar and
opens the [Updates](settings-system.md#updates) page, where an update starts after a dialog lists
what it will install.

While `updates.enableCheck` is on, the shell checks at start and then every
`updates.checkInterval` minutes (120):

- **Packages**: `/usr/lib/proscenio/proscenio-packages check` syncs a private copy of the package
  databases in `~/.cache/proscenio/pacman` through libalpm, which needs no root and leaves the
  system databases alone, and lists every installed package with a newer version in that copy.
  Each check holds a lock on `proscenio-check.lock` in that copy, waiting up to two minutes for a
  check or an update's plan still running, and then removes a `db.lck` a stopped check left
  behind. No check starts while a system update runs; a check asked for meanwhile runs when the
  update ends or is cancelled.
  When `paru` or `yay` is installed, its `-Qua` adds the AUR packages. Ignored packages do not
  count. `proscenio-packages check` fails on any exit status but 0. `-Qua` also exits 1 when nothing
  is pending, so it fails on any other status, or on 1 with anything on its error output but
  warnings, `::` and `==>` progress lines ending in `...`, and yay's notices about missing, orphaned, flagged or
  debug AUR packages, packages not in AUR, ignored upgrades and local versions newer than AUR; a
  line whose message starts with the word `error` always counts. Both run with `LC_ALL=C` and without `LANGUAGE`, only their
  `name old -> new` lines count as packages, and a failed command lists no packages. A line of
  `proscenio-packages check` can end with a tab and the package's upstream address, which the
  [Packages page](settings-system.md#updates) links to.
  The row and the indicator appear
  once the count reaches `updates.adviseUpdateThreshold` (1).
- **Flatpak**: when `flatpak` is installed and `updates.includeFlatpak` is on (the default), the
  check runs `flatpak remote-ls --updates --columns=application,version,branch,origin` once with
  `--user` and once with `--system`, with `LC_ALL=C` and without `LANGUAGE`, in the same check as
  the packages and without waiting for them. Each tab-separated line with an application ID is one
  update; apps and runtimes both count, and the count above includes them. A failed command lists
  nothing and writes one line to the shell's error output; it does not mark the check as failed.
  Without `flatpak` nothing runs and nothing about Flatpak appears.
- **The shell**: the build's version, `r<commits>.<hash>`, names the commit it was built from. The
  shell asks the GitHub API to compare that commit with `main` and counts the commits `main` is
  ahead. A build from a commit GitHub does not have, which it answers with **Not Found**, counts
  as up to date. When the request fails in any other way, such as no network or the API rate
  limit, the count and its commit list stay at the last result, 0 and empty before the first one.
- **Dotfiles**: when dotfiles are [registered](settings-system.md#registering-dotfiles), the check
  reads the registration again, finds the upstream of the branch checked out in its repository with
  `git symbolic-ref` and `git for-each-ref`, runs `git fetch --quiet` with a two-minute limit, and
  counts the commits from the installed commit to the upstream with `git rev-list --count`, listing
  them with `git log`. A detached checkout or a branch without an upstream reads **No upstream
  branch** and counts nothing; a failed fetch or count reads **Could not check for updates** and
  lists nothing. Git runs as the user with `LC_ALL=C`, `GIT_TERMINAL_PROMPT=0`, an empty `GIT_ASKPASS` and
  `SSH_ASKPASS_REQUIRE=never`, so it never asks for a password or passphrase. No check starts
  while a dotfiles update runs; a check asked for meanwhile runs when the update ends.

## The notification list

The last group fills the rest of the column, and is at least 170 px tall. It lists every
notification the shell holds, grouped by app with the newest group first, on the same cards the
popups use; [Notifications](notifications.md) describes the cards and what they take as input. An
empty list shows a placeholder that reads **Nothing**.

Under the list are two buttons with the count between them:

| Item | Does |
|---|---|
| `notifications_paused` | turns Do Not Disturb on and off; it is highlighted while on |
| *N* notifications | the number of notifications held; a label, not a button |
| `delete_sweep` | dismisses every notification |
