+++
title = "The background"
description = "The wallpaper window on each monitor, how the wallpaper is sized and slides with the workspaces, the wallpaper and clock it lends the lock screen, and the clock and weather widgets drawn over it."
+++

Each monitor gets one window on the bottom layer, under the application windows, that draws the
wallpaper and, over it, the desktop widgets: a clock and a weather card. The wallpaper is a little larger than the
screen and slides as you change workspaces, and the widgets slide with it a little further.

![The desktop with the wallpaper and the cookie clock widget](/img/screenshots/background-desktop.webp)

Most of what follows is set on the **Appearance › Background** page of the settings app (see
[Appearance settings](@/docs/settings-appearance.md)); the keys named here are in
`~/.config/proscenio/config.toml`.

## The window

- There is one background per monitor the shell runs on, which is every monitor unless
  `bar.screenList` names some of them (see [The bar](@/docs/bar.md)).
- It sits on the bottom layer, reserves no space and takes no input, except over a widget that can
  be dragged.
- `proscenio --no-background` starts the shell without it (see [Command line](@/docs/command-line.md)).
- A change of `background.wallpaperPath`, or of `background.perMonitor`, loads the new wallpaper at
  once.

**Fullscreen windows.** With `background.hideWhenFullscreen` on (the default, *Hide when a window
is fullscreen*), the background hides while a fullscreen window is on the workspace, or the
special workspace, the monitor shows. Only real fullscreen counts; a maximized window does not.

**Video wallpapers.** A `wallpaperPath` ending in `.mp4`, `.webm`, `.mkv`, `.avi` or `.mov` is
played by `mpvpaper`, one instance per monitor, started when the wallpaper is picked (see
[Wallpaper selector](@/docs/wallpaper-selector.md)). The background then draws no picture and stays
transparent over the video; the widgets still show.

## A wallpaper per monitor

With `background.perMonitor.enable` on (default off, *Wallpaper per monitor* on the Background
page), each monitor can have a wallpaper of its own. The table `background.perMonitor.wallpapers`
maps a monitor's connector name, as Hyprland names it, to an image:

```toml
[background.perMonitor]
enable = true

[background.perMonitor.wallpapers]
DP-2 = "/home/me/Pictures/Wallpapers/dunes.jpg"
```

- A monitor with no entry shows `background.wallpaperPath`. With the switch off, the entries stay
  in the file and are ignored.
- The [wallpaper selector](@/docs/wallpaper-selector.md) writes the entries. Choosing a picture for all
  monitors, or choosing a video, empties the table, also with the switch off; choosing one for the
  main display removes the main display's entry and sets `wallpaperPath`.
- The colors always come from `wallpaperPath`, which is the main display's wallpaper: the monitor
  named by `WAYLANDDRV_PRIMARY_MONITOR` in the Hyprland config (set as the main display on the
  Displays page), or the first monitor Hyprland lists when that is unset or not connected. Choosing
  a picture for any other monitor changes only that monitor's entry and does not regenerate the
  colors (see [Colors from the wallpaper](@/docs/colors.md)).
- Only images are chosen per monitor. A video wallpaper plays on every monitor, and choosing a
  picture for a monitor other than the main display stops the video on that monitor only.
- When Hyprland cannot be asked which monitor is the main display, a pick for a named monitor is
  stored as that monitor's entry and leaves `wallpaperPath` and the colors alone.
- Each monitor's lock surface shows that monitor's own wallpaper.
- The work safety check below looks at the path each monitor shows.

## Slideshow

With `background.slideshow.enable` on (default off), the shell changes the wallpaper by itself to a
picture from the [wallpaper selector](@/docs/wallpaper-selector.md)'s current folder: the folder it was
last left in, or the one it starts in. The pictures are the ones the selector lists, whatever its
search field holds.

| Setting | Key under `background.slideshow` | Default |
|---|---|---|
| Enable | `enable` | off |
| Interval (minutes) | `intervalMinutes` | `30`, from 1 to 1440 |
| Order | `order` | `random` |

- **Order.** `random` picks any picture other than the current wallpaper. `name` takes the next
  picture by file name, ignoring case, and wraps around to the first after the last; when the
  current wallpaper is not in the folder, it takes the first picture whose name sorts after the
  current one.
- **Nothing to change.** A missing or empty folder, or one whose only picture is the current
  wallpaper, leaves the wallpaper as it is until the next interval.
- **One monitor or all.** Without a [wallpaper per monitor](#a-wallpaper-per-monitor), the new
  picture is set for all monitors and the colors are regenerated. With one, every monitor gets a
  picture of its own, avoiding the pictures the other monitors just took while the folder has
  enough of them, and the colors are regenerated only for the main display's.
- **Timing.** The slideshow is a task of the shared [background loop](@/docs/architecture.md#the-background-loop),
  so it runs on the first tick after the interval has passed, counted from the moment it was
  turned on or from the previous change. Starting the shell does not change the wallpaper.
- **The selector.** While the wallpaper selector is open the slideshow skips its turn and waits for
  the next one. It does not pause while the screen is locked or a window is fullscreen.
- **Queue.** Every change goes through the same queue as a pick in the selector, so changes never
  overlap (see [Colors from the wallpaper](@/docs/colors.md)).

`proscenio ipc call wallpaperSelector next` makes the change at once, with the same rules, whether
or not the slideshow is on and whether or not the selector is open.

## Sizing

The wallpaper is scaled to cover the screen, so that neither axis leaves a gap, and then enlarged
by `background.parallax.workspaceZoom` (default `1.07`, shown as *Preferred wallpaper zoom* in
percent). That extra size is the distance the wallpaper can slide: for an image of the screen's
shape, at 1.07 a 2560-pixel-wide screen gets about 180 pixels of travel, whatever the image's
resolution. A wider image travels further. A zoom below 1 leaves the image smaller than the screen,
and it then sits centered and does not move.

The image size is read from the file's header, and the picture is decoded off the main thread
straight to its final size. The window is exactly the size of the scaled wallpaper and is placed
with layer-shell margins, so a slide moves the surface instead of redrawing it.

Each time a wallpaper loads, at start-up or after a change, it appears at a random point of its
travel and glides to its place over one second.

## Parallax

The wallpaper moves along one axis. Its position along that axis is a fraction from 0 (one end) to
1 (the other); the other axis stays centered.

| Setting | Key under `background.parallax` | Default | Effect |
|---|---|---|---|
| Depends on workspace | `enableWorkspace` | on | The fraction follows the active workspace. Off, the wallpaper stays centered. |
| Vertical | `vertical` | on | Slide up and down instead of sideways. |
| Vertical for tall wallpapers | `autoVertical` | off | Slide vertically when the image is taller than it is wide. |
| Depends on sidebars | `enableSidebar` | on | Nudge the wallpaper sideways while the [sidebar](@/docs/sidebar.md) is open. |
| Preferred wallpaper zoom | `workspaceZoom` | `1.07` | How much larger than the screen the wallpaper is, and so how far it can slide. |
| Widget movement | `widgetsFactor` | `1.2` | How far the widgets slide compared to the wallpaper. |

**The workspace fraction.** Workspaces are counted in groups of `bar.workspaces.shown` (default
10, the number of workspaces the bar shows). Let `last` be the higher of the active workspace and
the highest workspace that holds a window on this monitor; special workspaces do not count. The
wallpaper then spans `ceil(last / shown) × shown` workspaces, and workspace `n` sits at
`(n − 1) / (total − 1)`. With windows only on workspaces 1 to 4, workspace 1 is at the left end
and workspace 10 at the right; once a window exists on workspace 11 or beyond, the span becomes 20
workspaces.

**The sidebar nudge.** While the sidebar is open, `workspaceZoom / shown / 2` is added to the
horizontal fraction: 0.0535 of the travel with the defaults.

The wallpaper slides to a new position over 600 ms with an ease-out cubic curve. It re-places
itself when the sidebar opens or closes and each time the shell reads Hyprland's
[state snapshot](@/docs/hyprland.md#the-state-snapshot) again after one of the events listed there.
Changing a parallax setting, the fullscreen setting or `bar.workspaces.shown` rebuilds the
background windows, so the change shows at once.

## On the lock screen

The [lock screen](@/docs/lock.md) draws each monitor's wallpaper itself, from the pictures that monitor's
background has already loaded, at the place the background shows it: the sharp one, or, with the
blur on, a blurred copy that it zooms in by `lock.blur.extraZoom` (default `1.1`) over 400 ms, under
the shell's `colLayer0` at 30% of its opacity. The background window itself stays on the bottom
layer, under the lock.

| Setting | Key | Default |
|---|---|---|
| Enable blur | `lock.blur.enable` | on |
| Extra wallpaper zoom (%) | `lock.blur.extraZoom` | `1.1` |
| Blur radius | `lock.blur.radius` | `100` |

These are on **Privacy & Security › Screen Lock**, under *Style: Blurred* (see
[Power settings](@/docs/settings-power.md)). With the blur off, the lock screen shows the sharp wallpaper.
See [The lock screen](@/docs/lock.md) for the rest of the lock.

The background makes the blurred copy once per wallpaper and radius, whether or not the screen is
locked, off the main thread, not on every frame: the image is decoded at a reduced size (at most
eight times smaller, depending on the radius), blurred with three box passes whose combined spread
matches a Gaussian, and stretched over the wallpaper by the lock screen. The lock screen shares
the background's pictures and decodes none of its own.

## Desktop widgets

The clock and the weather card float over the wallpaper. Each has an **Enable** switch and a
placement:

| Placement | `placementStrategy` | Behavior |
|---|---|---|
| Draggable | `free` | The widget sits at its `x` and `y`. Drag it to move it; it grows to 105% while held, and on release its position is written to `config.toml`. |
| Random | `random` | The widget sits at a random spot at least 200 pixels from every edge, picked again for each new wallpaper. |

The widgets slide with the wallpaper, by `widgetsFactor / workspaceZoom` times the wallpaper's own
offset from center (about 1.12 times as far with the defaults).

The window takes input only over a widget that can be dragged: one that is enabled and set to
*Draggable*. Everywhere else, clicks go through to the desktop.

### The clock

![The cookie clock with the hour over the minutes](/img/screenshots/background-clock.webp)

Keys are under `background.widgets.clock`.

| Setting | Key | Default |
|---|---|---|
| Enable | `enable` | on |
| Placement | `placementStrategy`, `x`, `y` | `random`, 100, 100 |
| Show only when locked | `showOnlyWhenLocked` | on |
| Clock style | `style` | `cookie` |
| Clock style (locked) | `styleLocked` | `cookie` |
| Quote | `quote.enable`, `quote.text` | off, empty |

There are two styles:

- **Cookie**, a 230-pixel dial in the shape of a scalloped cookie, in the primary container color,
  with hands and a date in the styles below. The quote, when set, sits in a bubble under it.
- **Digital**, the time in large type, with the date and the quote under it.

The lock screen shows a clock of its own with these settings, in the `styleLocked` style: at the
center of the screen when `lock.centerClock` is on (the default), otherwise at the clock's own place
without the parallax slide, and with a "Locked" badge under it when `lock.showLockedText` is on
(also the default). Both are on the *Screen Lock* page. With `showOnlyWhenLocked` on, only the lock
screen's clock shows.

The clock follows `time.format` and `time.dateFormat` (see [System settings](@/docs/settings-system.md)).
It updates once a minute, or every second on the lock screen, while `time.secondPrecision`
is on, or when the time format shows seconds. A date format with seconds does the same while the
digital clock shows the date. It does not update while it is turned off, or while
`showOnlyWhenLocked` hides it. When the time moves back, or on by more than 90 seconds at once, such
as when the clock shows again after longer than that, the cookie's hands jump to it instead of
sweeping.

**Cookie options**, under `background.widgets.clock.cookie`:

| Setting | Key | Choices | Default |
|---|---|---|---|
| Sides | `sides` | 0 to 40 | 14 |
| Dial style | `dialNumberStyle` | `none`, `dots`, `full`, `numbers` | `full` |
| Hour hand | `hourHandStyle` | `hide`, `classic`, `hollow`, `fill` | `classic` |
| Minute hand | `minuteHandStyle` | `hide`, `classic`, `thin`, `medium`, `bold` | `classic` |
| Second hand | `secondHandStyle` | `hide`, `classic`, `line`, `dot` | `hide` |
| Date style | `dateStyle` | `hide`, `bubble`, `border`, `rect` | `hide` |
| Hour marks | `hourMarks` | on or off; drawn only with the `dots` or `full` dial | off |
| Digits in the middle | `timeIndicators` | on or off; not drawn with the `numbers` dial | on |
| Constantly rotate | `constantlyRotate` | on or off | on |
| Use old sine wave cookie implementation | `useSineCookie` | on or off | off |

The second hand shows only while `time.secondPrecision` is on. *Constantly rotate* turns the
cookie one full turn every 30 seconds; it redraws the dial on every frame, so it costs processor
time the whole time the clock is on screen.

**Digital options**, under `background.widgets.clock.digital`:

| Setting | Key | Default |
|---|---|---|
| Vertical | `vertical` | off |
| Animate time change | `animateChange` | on |
| Show date | `showDate` | on |
| Use adaptive alignment | `adaptiveAlignment` | on |
| Font family | `font.family` | Google Sans Flex |
| Font weight | `font.weight` | 350 |
| Font size | `font.size` | 90 |
| Font width | `font.width` | 100 |
| Font roundness | `font.roundness` | 100 |

Vertical puts the hours above the minutes. Adaptive alignment aligns the date and quote to the
left, center or right depending on which third of the screen the clock is in; it does not apply to
the vertical layout or to the centered clock on the lock screen. Width and roundness are
variable-font axes, so only fonts that have them, such as Google Sans Flex, respond to them.

### The weather card

A 200-pixel pill in the primary container color, with the temperature at the top right and the
weather symbol at the bottom left. Its keys are under `background.widgets.weather`: `enable`
(default off), `placementStrategy` (default `free`), and `x` and `y` (default 400 and 100). The lock
screen does not show it.

The card shows what the shell's weather service fetches, and the service runs only while
`bar.weather.enable` is on; without it the card shows `--°`. The location and units are set there
too (see [The bar](@/docs/bar.md)).

## Text color

The digital clock, its date and quote, and the clock's status badges use one text color:

- on the lock screen with the blur on, the shell's ordinary text color;
- otherwise, the hue of the primary color at 80% lightness when the primary color is dark, or at
  12% lightness when it is light.

On the cookie style, the badge and the quote bubble use the colors of their own background
instead.

## Work safety

With **Privacy & Security › Work safety › Hide sussy/anime wallpapers** on
(`workSafety.enable.wallpaper`), the background replaces the wallpaper with a flat color, three
quarters the shell's background color and one quarter primary, when both of these hold:

- the wallpaper's path contains one of `workSafety.triggerCondition.fileKeywords`;
- the name of the current network contains one of `workSafety.triggerCondition.networkNameKeywords`.

The path and the network name are compared in lowercase. While this is in effect, the clock shows a
"Wallpaper safety enforced" badge. Video wallpapers are never replaced. The keyword lists are edited
on the same page (see [System settings](@/docs/settings-system.md)).
