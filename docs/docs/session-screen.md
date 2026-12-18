---
title: Session screen
sidebar_label: Session screen
description: The full-screen power menu with its eight actions, how to move around it, what each action runs, and the warnings it shows before you leave.
---

# Session screen

The session screen is a full-screen menu for leaving the session: locking, sleeping, logging out,
restarting or shutting down. It covers the focused monitor, with the desktop showing faintly through
its background.

![The session screen with Lock selected](/img/screenshots/session.webp)

## Opening it

| Global shortcut | `proscenio ipc call session …` | Does |
|---|---|---|
| `sessionToggle` | `toggle` | Opens or closes the screen |
| `sessionOpen` | `open` | Opens it |
| `sessionClose` | `close` | Closes it |

The **Session** button in the [sidebar](sidebar.md) opens it too. It closes when the screen locks.

## The actions

Eight buttons sit in a grid of four columns:

| Button | Runs |
|---|---|
| Lock | `loginctl lock-session` |
| Sleep | `systemctl suspend`, or `loginctl suspend` if that fails |
| Logout | Closes every window ([open apps](#open-apps)), then `systemctl --user stop graphical-session.target` and `pkill -i Hyprland` |
| Reboot into… | Opens the list of the firmware's boot entries; picking one closes every window, makes that entry the next boot with `efibootmgr`, then reboots |
| Hibernate | `systemctl hibernate`, or `loginctl hibernate` |
| Shutdown | Closes every window, then `systemctl poweroff`, or `loginctl poweroff` |
| Reboot | Closes every window, then `systemctl reboot`, or `loginctl reboot` |
| Reboot to firmware settings | Closes every window, then `systemctl reboot --firmware-setup`, or the same through `loginctl` |

**Lock** asks logind to lock the session. What locks it is the program that answers logind's lock
signal, usually `hypridle` through its `lock_cmd`; the [lock screen](lock.md) page covers how to
point that at proscenio.

**Logout** stops `graphical-session.target` first, so the services that are part of the session,
the shell included, stop cleanly before Hyprland goes. The command runs in a scope of its own, so
stopping the shell does not cut it short.

### Open apps

Logout, Shutdown, Reboot, Reboot to firmware settings and Reboot into… first ask every app to quit
so it can ask whether to save. A process that handles `SIGTERM` receives it, which lets a
multi-window app such as a browser save its whole session. For any other process, each window is
asked to close the way its close button does. A window that hides to the tray on close counts as
closed, and an app listed in `close_shortcut_kept_classes` closes like any other, since that setting
guards only the keyboard shortcut.

When every window is gone, the action runs at once. If something is still open after two seconds, a
card appears at the top of the focused monitor, naming what keeps you from leaving and what happens
once it closes. There is one row per app: its icon, its name, the title of its first window and the
number of its other windows. Windows of one process, or with the same class, make one app, so the
save dialog an app opens while it waits joins its row. The shell's own windows, windows with neither
class nor title, and Hyprland's own "not responding" dialog are not listed. The card follows the apps
live, and the action runs by itself when the last one closes.

| Choice | Does |
|---|---|
| Click an app | Cancels the exit and focuses the app's newest window, switching the workspace, the special workspace or the monitor if needed |
| Log out anyway, Shut down anyway, Restart anyway | Sends `SIGTERM` to the processes of the remaining windows, then runs the action; with logind locks listed, runs the action first and sends `SIGTERM` only after it succeeds |
| Cancel, or Escape once the card has the keyboard | Stays in the session; apps that already closed stay closed |

The card is not full screen and takes the keyboard only after a click on it, so an app's own save
dialog stays visible and usable while the card waits. Nothing is ever stopped without an answer. The
exit is canceled when the screen locks, when the computer goes to sleep, and when the card's
monitor disappears and no other remains. Choosing another action while one waits replaces it.

For Shutdown, Reboot, Reboot to firmware settings and Reboot into…, programs that block shutdown
through logind (a `block` lock on `shutdown`, as `systemd-inhibit` lists them) are listed in the card
with the name and reason they gave. They do not apply to Logout. The anyway button runs
`systemctl … -i`, which logind allows only after an administrator authenticates
(`org.freedesktop.login1.power-off-ignore-inhibit` and its reboot counterparts), so the
[polkit agent](polkit.md) asks for a password. When locks are listed, the programs are stopped only
after logind accepted the command. If the password is refused or the command fails, no program is
stopped and the card stays. No `loginctl` fallback follows `-i`, so a refusal never raises a second
prompt. While the prompt is open, Cancel and new requests are ignored. Reboot into… runs `efibootmgr`
and the reboot under one `pkexec`, so it asks once and a refusal leaves the next boot unchanged.

### Reboot into…

The button shows only when the machine booted through UEFI (`/sys/firmware/efi` exists) and
`efibootmgr` is installed; without them, the grid has seven buttons.

It replaces the grid with a list of the labeled boot entries that `efibootmgr` prints, inactive
ones included, since the firmware boots those as the next boot all the same. Each row shows the
entry's label and its four-digit number; the entry the machine booted from says "Running now".
The rows follow `BootOrder`, and entries missing from it come after, as `efibootmgr` lists them. When exactly one label contains "Windows Boot Manager", that entry is
first, so Enter twice reboots into Windows.

Picking a row closes every window, sets `BootNext` to that entry's number with
`pkexec efibootmgr --bootnext`, which asks for authentication, and reboots. If authentication
fails, the windows are closed all the same, but the machine does not reboot. With no entries, the
caption says "No boot entries".

## Moving around

When the screen opens, **Lock** has the focus. Under the grid, a caption names the focused button.

| Key or mouse | Does |
|---|---|
| Arrow keys | Move the focus; at an edge of the grid they stop instead of wrapping |
| Enter | Runs the focused button |
| Escape | Closes the screen |
| Click on a button | Runs it |
| Click anywhere else | Closes the screen |

Running an action closes the screen.

In the list of **Reboot into…**, the first row has the focus and the caption names the focused
entry. Up and Down move between the rows and stop at the ends, Enter or a click reboots into the
focused entry, and Escape goes back to the grid. Holding Enter down does not repeat it, so the key
that opened the list does not pick an entry too.

## Warnings

Every time it opens, the screen checks for two things that leaving the session could break, and
shows a warning under the grid for each it finds:

| Warning | Shown when |
|---|---|
| There might be a download in progress. Check your Downloads folder. | `curl`, `wget`, `aria2c` or `yt-dlp` is running, or `~/Downloads` holds a `.crdownload` or `.part` file |
| Your package manager is running | `yay`, `paru`, `dnf`, `zypper`, `apt`, `apx`, `xbps`, `snap`, `apk`, `yum`, `epsi` or `pikman` is running, or `/var/lib/pacman/db.lck` exists |

## How it works

Each monitor the shell draws on has its own session screen, and the shortcuts and IPC calls act on
the focused monitor's. It is a surface on the `overlay` layer, namespace `proscenio:session`,
anchored to every edge and taking the keyboard exclusively while it is shown. The window is
`src/panels/sessionscreen.rs`, the actions run from `src/services/session/mod.rs`, and the boot
entries are read in `src/services/session/boot.rs`.

The wait for open apps belongs to one coordinator for the whole shell, `src/services/session/exits.rs`;
which windows and logind locks remain is decided in `src/services/session/blockers.rs`, and the card
is `src/panels/exitprompt.rs`. It polls Hyprland's window list twice a second and on every window
event, in a worker thread.
