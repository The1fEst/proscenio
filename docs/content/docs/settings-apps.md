+++
title = "Apps settings"
description = "The Apps page and its File types, Window rules and Games subpages, covering default applications, which app opens each file type, per-application Hyprland window rules, game windows, the terminal emulator and the login shell."
+++

The **Apps** page chooses the application for each kind of file and link, the terminal emulator and
the login shell, and gives single applications their own window behavior. Three subpages hang off it:
**File types**, for every file type one at a time, **Window rules** and **Games**.

## Default Apps

![The Apps page with a drop-down for each kind of default app](/img/screenshots/settings-apps.webp)

One box per kind of file or link: Web, Mail, Calendar, Music, Video, Photos, Text and Files. A box
lists the installed applications that the association files or the MIME cache name for the kind's
main type or one of its parent types, leaving out removed associations, each by the name its desktop
file gives. The one in use is the main type's default, or failing that the first application listed;
the box starts with **Not set** when there is none, and ends with **Other…**.

**Other…** opens a dialog over the settings window with every application that shows in menus,
sorted by name, a search field that matches the name, the desktop ID and the executable, and
**Cancel**. Picking one sets it for the kind.

| Kind | Main type | Also owns |
|---|---|---|
| Web | `x-scheme-handler/http` | `x-scheme-handler/https`, `text/html`, `application/xhtml+xml` |
| Mail | `x-scheme-handler/mailto` | |
| Calendar | `text/calendar` | |
| Music | `audio/mpeg` | a list of common audio types, and every other `audio/*` type |
| Video | `video/mp4` | a list of common video types, and every other `video/*` type |
| Photos | `image/png` | a list of common image types, and every other `image/*` type |
| Text | `text/plain` | a list of text and data types, every other `text/*` type, and every type that descends from `text/plain`, such as JSON, YAML, XML and scripts |
| Files | `inode/directory` | |

A type another kind lists stays with that kind. The "every other" types come from the installed
shared-mime-info database (`mime/types` and `mime/subclasses` under each XDG data folder).

### What a choice writes

The page reads the association files the way the XDG MIME applications spec lays them out:
`mimeapps.list` and `<desktop>-mimeapps.list` in `$XDG_CONFIG_HOME`, in each `$XDG_CONFIG_DIRS`
folder and in each `applications` data folder, and the `mimeinfo.cache` files.

A choice is written to `~/.config/mimeapps.list` in one pass. Every type the kind owns gets the
application as its only entry under `[Default Applications]` and as the first under
`[Added Associations]`, whether or not the application's desktop file declares that type. In the
same pass, entries in those two groups that name a desktop file that is not installed are dropped,
and a type left with none loses its line. Other lines, and `[Removed Associations]`, stay as they
were.

The page reads off the main thread, again after each choice, and again a second after the set of
installed applications changes.

### Terminal

The **Terminal** box lists the installed terminal emulators: the shown desktop entries whose
`Categories` include `TerminalEmulator`, sorted by name, each by the name its desktop file gives. It
reads and writes `apps.terminal` in `~/.config/proscenio/config.toml` (`kitty -1` when the key is
missing or empty), the command the launcher runs, with `-e` and the app's command, for applications
whose desktop entry asks for a terminal, and that the shell's own buttons and
`launch_first_available.sh --terminal` use.

The selected terminal is the entry whose program, compared by file name, is the first word of the
stored command, not counting leading `NAME=value` words. When no entry matches, the stored command
itself is shown as the selected item.

Choosing a terminal stores its `Exec` line with the field codes, such as `%U` and `%F`, removed.
When the stored command already starts with the same program, it stays as it is, so `kitty -1`
stays `kitty -1` when kitty is chosen. The box follows changes to the key and to the set of
installed applications.

### Shell

**Shell** is the user's login shell, read from the user's passwd entry. The list holds the shells
in `/etc/shells` that are installed, each named by its program: entries that name the same program
under `/bin` and `/usr/bin` appear once, with the `/usr/bin` path, and `rbash`, `git-shell`,
`systemd-home-fallback-shell` and `nologin` are left out. A login shell that is not in
`/etc/shells` is still shown as the selected item. Choosing another shell asks for the password in
the shell's own polkit prompt, then runs `pkexec /usr/bin/chsh -s <path> <user>`. When `chsh`
succeeds, the shell sets `SHELL` to the new path in its own environment, in Hyprland's environment
and in the systemd user manager's environment, so apps started afterward, terminals included, get
the new shell. The change applies to new logins and to terminals opened from now on; a terminal
that is already running, such as a single-instance kitty, keeps its shell until it is closed. When
the change fails or the prompt is canceled, the row shows the current login shell again, with the
error under it, and `SHELL` stays as it was.

## File types

Under **File types**, the **Every file type** link row opens the subpage. Its search field, which
has focus when the subpage opens, looks through every type GIO has registered with a `/` in its
name. Each typed word has to appear in the type or in its description.

Until something is typed, a line counts the known types. Then up to 40 matches show, each with the
type's icon, its description over the type, the application that opens it now (or "Nothing opens
it") and a chevron. A line under them counts the matches left out, or says that nothing matches.

Pressing a type opens **Open DESCRIPTION with**:

- **Recommended** lists GIO's recommended applications for the type, and **Also opens it** the
  rest of its fallback applications, the one in use marked with a check. A pick makes it the default
  for that type alone, in `~/.config/mimeapps.list`.
- **Reset** drops the user's associations for the type.
- **Other application…** opens the application dialog of Default Apps, for any installed
  application.
- **Cancel** closes the dialog.

A type no installed application declares shows "No installed application says it opens this type"
in place of the two lists. After a change, the list shows the new default.

## Window rules

![The Window rules subpage with the fields for adding a rule](/img/screenshots/settings-apps-window-rules.webp)

Under **Window rules**, the **Every window rule** link row opens the subpage. It holds **Add a rule**
and, below it, the **Rules** link row, which opens a subpage with the list. The link row's second
line names the classes that have rules, each once, or reads "No rules yet", and follows **Add rule**. The rules are the ones
the settings window owns: one line each in `~/.config/hypr/settings/apps.lua`, in this shape.

```lua
hl.window_rule({ match = { class = "^(firefox)$" }, float = true })
```

The **Rules** subpage lists them, each with the window class, what the rule does, and a remove
button; "No rules yet" stands in while there are none. Lines of any other shape in the
file are left alone and not listed.

**Add a rule** takes:

1. the window class, the one `hyprctl clients` reports as `class`; a box under the field lists the
   classes of the windows open now and fills the field with the one picked, and follows windows
   opening and closing; the class matches only itself, with the characters regular expressions
   treat specially escaped, so `org.kde.dolphin` is written `"^(org\\.kde\\.dolphin)$"`;
2. the kind of rule;
3. a value, for the two kinds that take one;
4. **Add rule**, live once there is a class.

| Kind | Rule written |
|---|---|
| Always floating | `float = true` |
| Always tiled | `tile = true` |
| Pinned to every workspace | `pin = true` |
| Opens fullscreen | `fullscreen = true` |
| No blur behind it | `no_blur = true` |
| No shadow | `no_shadow = true` |
| Square corners | `rounding = 0` |
| Draw without waiting for the screen | `immediate = true` |
| Takes focus when it asks | `focus_on_activate = true` |
| Never takes focus when it asks | `focus_on_activate = false` |
| Opacity (%) | `opacity = 0.01` to `opacity = 1`, from 1–100 %; 100 % when the field is empty, zero or not a number |
| Opens on workspace | `workspace = 3`, or a quoted name such as `workspace = "special:magic"` |

A class has at most one rule of each name: adding one replaces the class's earlier line with the
same rule, so **Takes focus when it asks** and **Never takes focus when it asks** replace each
other. Adding or removing a rule reloads Hyprland. The two focus rules make an exception for one
application to the **Let apps take focus when they ask for it** switch on
[Multitasking settings](@/docs/settings-multitasking.md).

## Games

Under **Games**, the **Recognize games** link row opens the subpage. It writes ordinary Hyprland
window rules to `~/.config/hypr/settings/games.lua`, so they apply without the shell running. A
window is a game when its class is `steam_app_` followed by anything, or `gamescope`, or one of the
classes in **Treat as a game**, and is not one of the classes in **Do not treat as a game**. A game
window carries the Hyprland tag `proscenio-game`; `hyprctl clients` shows it as `proscenio-game*`.
Everything starts off.

| Row | Effect |
|---|---|
| Recognize games | Writes the rules that tag game windows, and the [keys](@/docs/hyprland.md#shell-keys) Super + G (`gamesToggle`) and Super + Alt + G (`gameMarkToggle`), which exist only while it and [**Shell shortcuts**](@/docs/settings-input.md#keyboard-shortcuts) are on. Every other row, and both lists, are usable only while it is on. |
| Send games to their own workspace | Opens game windows on the special workspace `special:proscenio-games`, one game at a time: the other games [move to minimized workspaces of their own](@/docs/workspaces.md#several-games-on-the-games-workspace). |
| Open in the background | Opens the games workspace without showing it; usable while games have their own workspace. |
| Display | **Automatic**, **Main display**, or one of the connected displays, each by its model and name; usable while games have their own workspace. |
| Game content and tearing | Marks game windows as game content (`content = "game"`) and lets them draw without waiting for the screen (`immediate = true`). |
| Show games in the bar | Ends the bar's workspace row with a [joystick cell](@/docs/workspaces.md#the-games-cell) while a game window is open; a click on it [switches to a game](@/docs/workspaces.md#switching-to-a-game). Stored as `bar.workspaces.showGames` in `config.toml`, apart from the window rules. |
| Hide the on-screen display over games | On while every indicator under **Indicators to hide** is on; a click turns all of them on, or all off when they already are. Hides the [on-screen display](@/docs/osd.md#where-and-for-how-long) on a monitor that has a game on screen. Off by default, apart from the window rules. |
| Indicators to hide | Opens a page with one switch per [indicator](@/docs/osd.md#where-and-for-how-long): volume, brightness (with gamma), keyboard brightness, Caps Lock, Num Lock, keyboard layout, microphone, audio output and power profile. Stored as `games.hideOsdIndicators.*` in `config.toml`; a switch not stored takes the value of `games.hideOsd`. Usable while **Recognize games** is on. |
| Hide notifications over games | Shows no [notification popup](@/docs/notifications.md#popups) while a game is on screen on the monitor that shows popups. Stored as `games.hideNotifications` in `config.toml`, off by default, apart from the window rules. |
| Keep the screen on while a game is on screen | Holds an idle and sleep inhibitor while a game is on screen on any monitor, so the screen does not dim, lock, turn off or suspend. It is independent of [Keep awake](@/docs/quick-toggles.md#keep-awake). Stored as `games.keepScreenOn` in `config.toml`, off by default. |
| Hide privacy indicators | Chooses where the [privacy dots](@/docs/bar.md#privacy-indicator) stay hidden: **Nowhere**, **Over games** or **Over fullscreen windows**. The same choice is on [Appearance → Bar](@/docs/settings-appearance.md#appearance). Stored as `bar.hidePrivacyDots` in `config.toml`, **Nowhere** by default. |

A game is on screen on a monitor while that monitor shows the workspace the game window is on, the
games workspace included. Focus does not matter, and a game on a workspace no monitor shows is not on
screen.

**Display** chooses where the games workspace opens. **Automatic** opens a game on the
[main display](@/docs/settings-displays.md), and moves an existing games workspace there, unless **Open in
the background** is on; with it on, the workspace stays where it is until a game is shown from the
shortcut, the bar or the game picker, or a minimized game returns, which moves it to the display
that has the focus. **Main display** opens it on the [main display](@/docs/settings-displays.md), and
follows it when the main display changes, or moves to the first connected display while the chosen
one is gone. A named display binds the workspace to that display. Choosing a display, or changing
the main display while **Main display** is chosen, moves a games workspace that already exists to
that display, keeping it shown or hidden as it was. A display that is stored but not connected is
listed as its name followed by "(not connected)"; while it is missing, the workspace stays where it
is, and a new one is created on the display that has the focus. A game that asks for a display of
its own is ignored while games have their own workspace.

Below the rows, three link rows open a subpage each: **Treat as a game**, **Do not treat as a
game** and **Apps the close shortcut leaves open**. A link row shows the classes of its list, or
"None". The first two are usable only while **Recognize games** is on. A subpage shows what its list
means, then a field for a class with a box under it that lists the classes of the windows open now,
and **Add**, as **Add a rule** on the Window rules subpage does, and below them the list, each class
with a remove button ("None" stands in while a list is empty). A class matches only itself, and a
class in both of the first two lists is not treated as a game.

The `gameMarkToggle` [shortcut](@/docs/shortcuts.md#games) edits the lists for the focused window. On a
window that is not a game it adds the window's class to **Treat as a game**, removes it from **Do not
treat as a game**, reloads Hyprland and moves the window to the games workspace, which opens even
with **Open in the background**. On a game it removes the class from **Treat as a game**, adds it to
**Do not treat as a game** when the class is `steam_app_` followed by anything or `gamescope`, or when
the window is a Steam game, and returns the window to the workspace shown on its monitor.

While **Recognize games** is on, the shell examines each open window once. A window whose process
has `SteamAppId` set to a nonzero number in its environment, and whose executable lies in a folder
named `steamapps` or `compatibilitytools.d`, is a Steam game: the shell adds its class to **Treat as
a game** and reloads Hyprland, which tags the window at once. The window moves to the games
workspace at once, hidden with **Open in the background** and shown without it, while **Send games
to their own workspace** is on. **Game content and tearing** marks it from the next launch. A class
in **Do not treat as a game** is never added. A class removed from **Treat as a game** returns the
next time a Steam game with that class is open, unless it is in **Do not treat as a game**.
Switching **Recognize games** off keeps both lists and every other row's setting; the file keeps all
its lines, each with `enabled = false`, and switching it on again restores them. Every change to the
window rules reloads Hyprland.

**Apps the close shortcut leaves open** is edited the same way and does not depend on
**Recognize games**. While the active window's class is in the list, the key that closes the active
window does nothing. The dock, the overview, the title bar buttons and every other way to close the
window still close it. The list is stored as `apps.closeShortcutKeptClasses` in `config.toml`, empty
by default, and takes effect at once for windows that are already open, without reloading Hyprland.
[The close shortcut](@/docs/hyprland.md#the-close-shortcut) describes how the bind is changed.
