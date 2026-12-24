+++
title = "Lock screen"
description = "How proscenio locks the session with ext-session-lock, what the lock screen shows, unlocking with a password through PAM or a fingerprint through fprintd, the keyring, and Hyprlock as the alternative."
+++

proscenio locks the session itself, through the `ext-session-lock-v1` protocol. While the lock
holds, all input goes to the lock screen, which shows the wallpaper, blurred by default, and the
clock, with the password field and a few controls along the bottom edge.

![The lock screen](/img/screenshots/lock.webp)

The [login screen](@/docs/login-screen.md) shows the same screen before a session exists.

## Locking

| Way | Locks |
|---|---|
| The `lock` global shortcut | At once |
| `proscenio ipc call lock activate` | At once |
| `lock.launchOnStartup` | When the shell starts in a new Hyprland session |
| Starting the shell while the session is locked | At once, see [Restarting while locked](#restarting-while-locked) |
| `loginctl lock-session` | When the program that answers logind's lock request starts the lock |

`loginctl lock-session` is what the [session screen](@/docs/session-screen.md)'s **Lock** button, the
automatic screen lock and **Lock before sleep** run. logind passes the request to the session, and `hypridle`
answers it by running its `lock_cmd`. Setting the automatic screen lock or turning **Lock before sleep** on
writes a `lock_cmd` for proscenio into a file that has neither one nor a `source` line. To have those lock
with proscenio in a file with another command, set it in `~/.config/hypr/hypridle.conf`:

```ini
general {
    lock_cmd = proscenio ipc call lock activate
}
```

Locking while the screen is already locked does nothing. **Launch on startup** compares Hyprland's
instance signature with the one stored in `~/.local/state/proscenio/states.json` by the previous
start, so restarting the shell inside the same session does not lock it again.

`lockFocus` and `proscenio ipc call lock focus` give the password field the keyboard again, for when
Hyprland takes it away after the machine wakes up.

proscenio holds a logind `delay` inhibitor for sleep. When the machine is about to sleep, it keeps
the sleep waiting until the lock screen has finished appearing and the compositor has shown that
frame, for at most 2 seconds, or 500 ms when no lock starts. After waking, it replaces the lock
surfaces of the monitors still connected with new ones, because a frame sent just before sleep may
never be confirmed, and GTK draws nothing more until it is. Every connected monitor without a lock
surface then gets one.

### Restarting while locked

When the shell crashes or restarts while the screen is locked, Hyprland keeps the session locked and
shows its "lockdead" screen. The shell that starts next locks again at once and takes the password
as before; for Hyprland to hand the session to the new lock, `misc.allow_session_lock_restore` has
to be on, and without it the "lockdead" screen stays.

While its lock holds, proscenio sets logind's `LockedHint` on the session, which
`loginctl show-session --property=LockedHint` shows, and it clears the hint when the lock lifts. At
start, the shell decides:

| Hyprland's lock state | Hyprland instance | `LockedHint` | Locks |
|---|---|---|---|
| Locked | Any | Any | Yes |
| Unlocked | The same as at the previous start | Any | No, and a set hint is cleared |
| Unknown, without `hyprland-lock-notify-v1` | The same as at the previous start | Set | Yes |
| Unknown, without `hyprland-lock-notify-v1` | The same as at the previous start | Not set | No |
| Unlocked or unknown | New | Set | Yes |
| Unlocked or unknown | New | Not set | Only with `lock.launchOnStartup` |

Within one Hyprland instance, Hyprland's own state decides, so a hint left set by a shell killed
right after unlocking never locks an open desktop. The hint decides when Hyprland itself was
restarted inside the same logind session while locked, which would otherwise open the desktop.

## What the lock screen shows

Each monitor's lock surface is opaque and draws the whole lock screen itself, so nothing under it
shows through:

- The background color (`colLayer0Base`) fills the surface, and shows wherever the wallpaper
  does not cover the screen.
- Over it, the [lock screen wallpaper](#a-lock-screen-wallpaper) when one is set, or the wallpaper
  the monitor's [background](@/docs/background.md) has loaded, at the same place on the screen. With
  `lock.blur.enable` on (the default), the lock screen shows a copy blurred by `lock.blur.radius`
  (100): the lock screen wallpaper's own, or the background's. It lies under `colLayer0` at 30 % of
  its opacity and zooms in by `lock.blur.extraZoom` (110 %) over 400 ms. Until the blurred copy is
  ready, and always with a radius of 0, the sharp wallpaper shows that way. With the blur off, the
  sharp wallpaper shows as on the desktop.
- Its own copy of the background's clock, in the locked style
  (`background.widgets.clock.styleLocked`): at the center of the screen with `lock.centerClock`,
  otherwise at the clock's own place (its `x` and `y`, or the desktop clock's random spot) without
  the parallax slide, and with a "Locked" badge with `lock.showLockedText`. Both are on by default.

A monitor with a video wallpaper, no wallpaper, the work safety veil, or a wallpaper that has not
loaded yet shows the background color with the clock. A shell started with `--no-background` shows
no clock, and no wallpaper unless a lock screen wallpaper is set. A monitor connected while the
screen is locked gets a lock surface of its own; one added after the lock was confirmed starts at
its final zoom, as does a replacement surface. The notification popups and the on-screen
keyboard hide, and the session screen closes. Keyring prompts wait until the screen
unlocks.

### A lock screen wallpaper

`lock.wallpaperPath` names an image that every monitor's lock screen shows instead of the desktop
wallpaper; empty, the default, keeps the desktop wallpaper of each monitor. The image covers each
screen, centered, and takes the same blur, wash and zoom. Videos are not supported: with a video
file, or a file that cannot be read, the lock screen shows the desktop wallpaper. The work safety
check also looks at this path.

proscenio decodes the image once, when the key is set, and again only when the key, the file's
modification time, the blur settings or the monitors' sizes change, or after a failed read; it
checks these at each lock and on changes of the settings, and does not decode at each lock. It
decodes the image at the size that covers the largest monitor, never above the image's own size
except for an SVG, and keeps only the part that some monitor shows. With the blur on it keeps only
the blurred copy, decoded at a reduced size like the background's, and blurred so that it matches
`lock.blur.radius` on the monitor that enlarges it most. Clearing the key drops the image. Until a
newly set image has loaded, the lock screen shows the background color there; while the same file is
decoded again, it keeps showing the previous copy.

The lock screen then also takes its colors from that image: the clock, the badge, the password
field, the buttons and the wash use a palette made from the image's main color, with the scheme
generated for the desktop palette (or `appearance.palette.type` before the first generation) and the
desktop's light or dark mode. The color is picked from the whole image while it is decoded, so it
costs no second read, and the palette is made again only when the image, the desktop palette, the
accent or the shell theming switch changes; while a new image decodes, the lock keeps its previous
colors. With an accent color set (`appearance.palette.accentColor`), or with shell theming off
(`appearance.wallpaperTheming.enableAppsAndShell`), the lock screen keeps the desktop's colors, as
the desktop itself does. Nothing outside the lock screen changes, and on unlock the lock's colors
fade out with it.

Keep Hyprland's `misc.session_lock_xray` off, its default: only then does Hyprland draw no
workspaces under the lock. Until a monitor's lock surface has drawn its first frame, Hyprland then
shows black there, and its "lockdead" screen when the surface is missing for longer than
`misc.lockdead_screen_delay`. With the option on, the windows show on a monitor until its lock
surface has drawn. proscenio only reads the option: when it is on once Hyprland has confirmed the
lock, or after a config reload during the lock, the journal gets a line starting with `lock:`. With
`lock.useHyprlock`, proscenio does not read it.

Along the bottom edge, three groups grow into place:

| Group | Holds |
|---|---|
| Left | Your full name from `/etc/passwd`, or your username; the keyboard layout; the Fcitx tray item while Fcitx runs |
| Middle | The fingerprint symbol when a reader is set up, the password field, and the confirm button |
| Right | The battery level when there is a battery, and the sleep, power off and restart buttons |

The battery shows a bolt while charging, and turns to the error color at or below `battery.low`
(20 %) when it is not charging.

## Typing the password

All monitors share one password field: what is typed on one shows on every one. Moving the pointer,
clicking or pressing a key gives the field the keyboard.

- With `lock.materialShapeChars` on (the default), each character shows as a shape, the seven shapes
  taking turns, fading from the accent color. With it off, the field shows ordinary dots.
- Escape clears the field, and so do ten seconds without a key.
- Holding Control turns the confirm button into a coffee cup: Ctrl+Enter unlocks and turns on
  **Keep awake**, the idle inhibitor of the [quick toggles](@/docs/quick-toggles.md).
- While Caps Lock is on, "Caps Lock is on" shows above the field.

## Unlocking

Enter or the confirm button checks the password with PAM's `login` service, on a thread of its own so
the screen stays responsive. An empty field is not checked.

- Right: the lock screen turns into the monitor's desktop background over 400 ms, then the lock
  lifts. The zoom, blur and wash go away, the lock screen wallpaper, when set, fades into the
  desktop wallpaper at the place the background shows it, and the clock and the groups along the
  bottom fade out, so the last frame of the lock shows the background's wallpaper; the windows and
  the desktop widgets appear when the lock lifts. A monitor without a desktop wallpaper fades to the
  lock screen's background color, which can differ from what the desktop shows there, and one with
  the work safety veil to the veil. The field and the power buttons do nothing meanwhile, and a
  monitor that gets a lock surface during the fade starts at its end. If a lock surface draws no
  frames, the lock lifts after one second at the latest. A lock request or a coming sleep during the
  fade keeps the screen locked and puts the lock screen back. A fingerprint unlocks the same way; a
  lock lifted by another program or by Hyprland ends at once.
- Wrong: the field empties and shakes. Error and informational messages PAM sent during the check
  show above the field in the error color, one per line, and the field reads "Enter password";
  `pam_faillock`, for example, says that the account is locked and for how many minutes. Without a
  message the field reads "Incorrect password". The messages stay until the next check.

### Fingerprint

When the lock starts, proscenio asks fprintd on the system bus for the default reader and for the
fingers enrolled for you. With at least one finger, the fingerprint symbol shows left of the field
and the reader starts verifying.

- A matching finger unlocks, as the right password would.
- Three fingers that do not match stop the reader until the next lock.
- Any other result that ends a verification, such as the reader disconnecting, starts it again a
  second later.

The reader is released when the lock lifts.

### Power off and restart

The power off and restart buttons act at once. With `lock.security.requirePasswordToPower` on, a
click arms them instead: the button lights up, and the next successful password or fingerprint
powers off or restarts instead of unlocking. A second click disarms it, and so does the field
clearing itself after ten seconds; a password already being checked keeps the action it was
submitted for, and the field waits with clearing until the check has ended. The sleep button
suspends at once either way.

Power off and restart ask the open apps to close first, as on the [session screen](@/docs/session-screen.md#open-apps).
If programs are still open after two seconds, the notice above the field says so without naming them,
and the exit is dropped. Choosing the same button again within ten seconds, with the password if it
is required, stops those apps and powers off or restarts. Unlocking drops the request.

When programs that block shutdown through logind are listed, the notice says that something keeps the
computer from turning off or restarting and that it has to be unlocked first. The exit is dropped and
no program is stopped, however often the button is chosen: the password prompt that closing them
anyway raises would sit under the lock. A lock that appears after the first choice is found again
when the button is chosen a second time.

### The keyring

With `lock.security.unlockKeyring` on (the default), unlocking with a password also unlocks the
keyring of the Secret Service, such as GNOME Keyring or
[oo7](@/docs/installing.md#services-on-the-session-bus), with it:

- If the `login` keyring is locked, proscenio unlocks it in the running service.
- If there is no `login` keyring, proscenio creates one with that password, labels it "Login", and
  makes it the default keyring when none is set.
- A keyring password prompt that waited while the screen was locked is answered with the same
  password, once. See [Keyring prompt](@/docs/keyring-prompt.md).

The keyring gets only the password PAM has just accepted, and never an empty one, so a fingerprint
unlock leaves the keyring as it is.

## Hyprlock instead

With `lock.useHyprlock` on, and `hyprlock` installed, every way of locking starts `hyprlock`
instead, unless it is already running, and Hyprlock's own config decides what it shows. Without
`hyprlock` the setting has no effect.

## Settings

The settings are under **Privacy & Security › Screen Lock** in the [settings](@/docs/settings.md), with the
automatic lock timeout and **Lock before sleep**, which edit `hypridle.conf`.

| Key in `config.toml` | Default | Setting |
|---|---|---|
| `lock.useHyprlock` | `false` | Use Hyprlock (instead of proscenio) |
| `lock.launchOnStartup` | `false` | Launch on startup |
| `lock.security.requirePasswordToPower` | `false` | Require password to power off/restart |
| `lock.security.unlockKeyring` | `true` | Also unlock keyring |
| `lock.wallpaperPath` | empty | Wallpaper (empty: Same as desktop) |
| `lock.centerClock` | `true` | Center clock |
| `lock.showLockedText` | `true` | Show "Locked" text |
| `lock.materialShapeChars` | `true` | Use varying shapes for password characters |
| `lock.blur.enable` | `true` | Enable blur |
| `lock.blur.extraZoom` | `1.1` | Extra wallpaper zoom (%) |
| `lock.blur.radius` | `100` | Blur radius |

## How it works

`src/panels/lock/` is the lock screen. It locks through the session lock of the
`gtk4-layer-shell` library, whose functions `src/platform/wayland/sessionlock.rs` declares.
`src/platform/security/pam.rs` runs the PAM conversation, and `src/platform/dbus/fprint.rs` drives
fprintd's `net.reactivated.Fprint` interface.

1. proscenio asks Hyprland for the lock.
2. For every monitor the library reports, proscenio assigns a lock surface and gives its password
   field the keyboard. Each monitor has one lock surface, also when it is connected while the
   screen is locked. A monitor that is disconnected loses its lock surfaces. For 2 seconds
   after Hyprland confirms the lock, and after each lock surface that appears later, proscenio
   keeps each window's frame clock running. A window whose frame clock has not run for a second at
   the end is replaced with a new lock surface. Each display connector gets at most two
   replacements, counted afresh at each lock, each wake and each time the display reconnects. Each
   replacement writes a line starting with `lock:` to the journal, and so does a stalled window
   once both are used up.
3. If Hyprland has not confirmed the lock within six seconds, proscenio shows the surfaces it hid
   again and stops the fingerprint reader, but keeps the request, because the
   library cannot withdraw a lock that is still pending. When Hyprland confirms it later, they hide
   again, the reader starts again, and the lock screen takes a password or fingerprint as usual.
   Locking again while the request is pending does nothing.

proscenio also follows the session's lock state through `hyprland-lock-notify-v1`
(`src/platform/wayland/locknotify.rs`). Once its lock has been confirmed, a session that turns
unlocked means another program lifted it, and proscenio drops its own lock. At start, proscenio
waits for Hyprland's answer to the lock notification request, which reports a session that is
already locked, before it decides whether to lock.
`src/platform/dbus/lockhint.rs` reads and sets `LockedHint` on logind's
`/org/freedesktop/login1/session/auto`.

The fingerprint goes through fprintd's D-Bus interface rather than a second PAM conversation,
because a D-Bus verification can be stopped when the password unlocks first, and a blocking
`pam_authenticate` cannot.

The keyring is unlocked over the Secret Service API on the session bus: `UnlockWithMasterPassword`
or `CreateWithMasterPassword` on `org.gnome.keyring.InternalUnsupportedGuiltRiddenInterface`, inside
a `plain` session. GNOME Keyring and oo7 both have this interface; another Secret Service without it
keeps its keyring as it is. A keyring created this way lives at
`/org/freedesktop/secrets/collection/login`.
