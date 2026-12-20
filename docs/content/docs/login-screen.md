+++
title = "Login screen"
description = "proscenio as a greetd greeter, with the look of the lock screen, what it asks, how it picks the user and the session, and how to set it up."
+++

`proscenio greeter` is a login screen for [greetd](https://sr.ht/~kennylevinsen/greetd/). It looks and
types like the [lock screen](@/docs/lock.md) and starts the Hyprland session once PAM accepts the password.
It runs as greetd's unprivileged `greeter` user, before anyone has logged in, and reads nothing under
`/home`, so it works while the homes are still encrypted.

## What it shows

Each monitor gets a surface on Hyprland's overlay layer with the wallpaper, the clock and the groups
along the bottom edge that the [lock screen](@/docs/lock.md#what-the-lock-screen-shows) has. The differences:

- The clock has no "Locked" badge.
- There is no fingerprint symbol: the screen asks for a password only.
- There is no Fcitx tray item.
- Control does not turn the confirm button into a coffee cup.
- Super+Space or a click on the keyboard layout switches to the next layout. The binds of the
  session's Hyprland do not exist here.
- With more than one account, a button next to the name switches to the next one, and the Up and Down
  keys go through them.

Sleep, power off and restart work as on the lock screen. `lock.security.requirePasswordToPower` counts
while the account that set it is selected: an armed button then powers off or restarts once PAM has
accepted the password, without starting a session.

## Logging in

Enter or the confirm button starts a login with the name on the screen. PAM's `greetd` service decides
what it takes:

- The first secret PAM asks for gets the password from the field.
- Any further question shows above the field, which then takes the answer: hidden for a secret,
  readable for anything else. The field does not clear itself while a question waits. Escape empties
  the field, and Escape in an empty field gives up the login.
- Informational messages show above the field in the normal text color and errors in the error color.
- While PAM works, the field and the confirm button do nothing. Neither does an empty field, unless it
  answers a question.
- When PAM refuses, the field empties and shakes, and reads "Incorrect password" unless PAM sent an
  error message. The next password starts a new login.

The password is wiped from memory once PAM has accepted or refused it, and is never logged.

## Users

The screen offers the accounts of `/etc/passwd` whose ID lies between `UID_MIN` and `UID_MAX` of
`/etc/login.defs`, except those whose shell is `nologin` or `false`. Accounts that exist only in
systemd-homed or on a directory server do not appear. The account that logged in last is selected; its
name is in `/var/lib/proscenio/greeter-state/last-user`.

## Files of its own

`/var/lib/proscenio/greeter-state/` is the home of the screen and its Hyprland. Only the `greeter` user
can open it. It holds the account that logged in last, the Hyprland settings of the selected user and
the caches of the programs, such as compiled shaders, with Hyprland's crash reports in
`.cache/hyprland/`. The settings and colors in use and the built-in wallpaper are copied to
`$XDG_RUNTIME_DIR/proscenio-greeter/`, which goes with the `greeter` user's runtime folder.

## Session

The session is the `Exec` line of `/usr/share/wayland-sessions/hyprland.desktop`, started with
`XDG_CURRENT_DESKTOP` and `XDG_SESSION_DESKTOP` from its `DesktopNames`. Without a usable entry it is
`start-hyprland`. There is no menu for other sessions.

## Appearance

The session shell writes what the screen needs to `/var/lib/proscenio/greeter/<user>/`, a folder that
belongs to that user. It does so three seconds after the last change to the settings, the colors, the
wallpaper or the monitors, and writes only the files whose content differs. Nothing is written while
`/var/lib/proscenio/greeter` does not exist; the shell looks for it when it starts.

Everyone on the computer can read that folder, before any login and whether or not the home is
encrypted:

| In it | What |
|---|---|
| `<sha256>.ppm` | The wallpaper of the lock screen as it is shown there, blurred when `lock.blur.enable` is on, once per different picture |
| `appearance.json`, `settings` | The fonts, the transparency, the time and date formats, the interface language, the battery level that counts as low, `requirePasswordToPower`, the lock screen's blur and text shapes, and the clock's style and place |
| `appearance.json`, `palette` | The lock screen's colors |
| `appearance.json`, `monitors` | Each monitor's connector, mode, position, scale and rotation |
| `appearance.json`, `keyboard` | The keyboard layouts, variants, options, model and rules |

The clock's quote is in the settings only while `background.widgets.clock.enable` and
`background.widgets.clock.quote.enable` are on. The wallpaper's path is never written. A wallpaper
whose path contains a keyword of the [work safety](@/docs/background.md#work-safety) setting is left out on
every network while that setting is on, though its colors stay in the palette. A video wallpaper and a
picture over 64 MiB, which is about 22 million pixels, are left out too.

The screen trusts none of it. It reads regular files that belong to that user and follows no links,
takes at most 256 KiB of `appearance.json` and 64 MiB of a wallpaper, and drops every value outside its
expected range. The fonts have to be installed for the whole system; a font in the user's home is
replaced by a fallback.

An account that has not logged in yet, or whose `appearance.json` cannot be used, gets the look of a
first start: the built-in wallpaper, blurred and zoomed by the default settings, the colors that
[Colors](@/docs/colors.md) generates from it, the keyboard from `/etc/vconsole.conf` and each monitor in its
preferred mode. The colors are dark when the system's default for `color-scheme` in
`org.gnome.desktop.interface` is `prefer-dark`, and light otherwise. A file in
`/usr/share/glib-2.0/schemas` ending in `.gschema.override` sets that default, and
`glib-compile-schemas /usr/share/glib-2.0/schemas` applies it:

```ini
[org.gnome.desktop.interface]
color-scheme='prefer-dark'
```

The built-in wallpaper also stands in when the list of wallpapers or the exported picture is missing or
broken. The background stays plain only for an account whose list of wallpapers is empty.

A monitor that the session turns off lights up here, so that a computer started without its other
monitors still shows the screen.

The folder is created with the sticky bit, like `/tmp`, so a user can change their own export only.
To stop the export, delete `/var/lib/proscenio/greeter` and its line in
`/etc/tmpfiles.d/proscenio-greeter.conf`, then restart the shell.

## Setting it up

The package installs these files in `/usr/share/proscenio/greeter` and enables none of them:

| File | Goes to | What |
|---|---|---|
| `hyprland.lua` | stays there | The config of the Hyprland that shows the screen: no binds, no animations, and it exits when the screen does |
| `greetd.toml` | `/etc/greetd/config.toml` | Starts that Hyprland as the user `greeter` on the first virtual terminal, with its output in the journal, `/var/lib/proscenio/greeter-state` as its home and GSettings kept in memory |
| `tmpfiles.conf` | `/etc/tmpfiles.d/proscenio-greeter.conf` | Creates the folders under `/var/lib/proscenio` |

The package also installs `/usr/lib/systemd/system/greetd.service.d/proscenio.conf`, which applies to
`greetd.service` whenever proscenio is installed. It makes greetd wait up to 10 seconds for a render
node, so that it does not start before the GPU module has loaded, and opens a text login on the first
virtual terminal when the screen keeps failing. A file of the same name in
`/etc/systemd/system/greetd.service.d/` would override it. While greetd shows this screen, an update through
[Updates](@/docs/settings-system.md#updates) removes such an older copy and copies newer `greetd.toml` and
`tmpfiles.conf` into `/etc`.

[System › Optional features](@/docs/settings-system.md#optional-features) sets it up with the row **The
proscenio login screen**, which installs `greetd` and does the steps below in the same call, and
also:

- removes an older `/etc/systemd/system/greetd.service.d/proscenio.conf`, after a backup;
- adds `pam_oo7.so` to `/etc/pam.d/greetd` when oo7's PAM module is installed and the file loads
  neither `pam_oo7.so` nor `pam_gnome_keyring.so`: an `-auth` line, and a `-session` line with
  `auto_start`, at its end. A file that is a symbolic link, or has a control such as
  `[success=1 default=ignore]` or a line ending in a backslash, is left alone, and the log says to
  add the lines by hand;
- disables the display manager that `/etc/systemd/system/display-manager.service` names. When
  `greetd.service` cannot be enabled, it enables that display manager again and the installation
  fails, so the computer keeps a login;
- turns off `lock.launchOnStartup`, or the session would ask for the password a second time.

By hand, as root, with `greetd` installed:

```bash
cd /usr/share/proscenio/greeter
install -Dm644 greetd.toml /etc/greetd/config.toml
install -Dm644 tmpfiles.conf /etc/tmpfiles.d/proscenio-greeter.conf
systemd-tmpfiles --create /etc/tmpfiles.d/proscenio-greeter.conf
systemctl daemon-reload
systemctl disable sddm.service
systemctl enable greetd.service
```

Name the display manager in use instead of `sddm.service`, if it is another one.

The session shell exports its appearance the next time it starts.

Set up by hand, keep `lock.launchOnStartup` off, its default, or the session asks for the password a
second time.

## When it does not come up

The screen exits when it has no Wayland display, no layer shell or no connection to greetd, and when
no surface has drawn a frame within 10 seconds. Without a monitor it waits for one. Hyprland exits with it, greetd ends, and systemd starts
greetd again. After five starts within two minutes systemd gives up and opens a text login on the first
virtual terminal. A computer where no render node appears within 10 seconds starts greetd anyway.

At any time, Ctrl+Alt+F2 opens a text login on another virtual terminal.

What the screen reported, GTK's warnings included, is in the journal under `proscenio-greeter`, and
the output of its Hyprland under `proscenio-greeter-hyprland`:

```bash
journalctl --boot --identifier=proscenio-greeter --identifier=proscenio-greeter-hyprland
```
