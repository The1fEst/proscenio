+++
title = "Overview and launcher"
description = "The overview's search field, which launches apps, calculates, runs commands and actions and searches the clipboard and emoji, and its grid of workspaces with live window pictures."
+++

The overview opens at the top of the focused monitor. It holds a search field and, under it while
the field is empty, a grid of workspaces with a live picture of every window. Typing hides the grid
and lists results instead.

![The overview with its workspace grid](/img/screenshots/overview.webp)

![The launcher listing results for "dol"](/img/screenshots/search.webp)

## Opening it

| Global shortcut | `proscenio ipc call search …` | Does |
|---|---|---|
| `searchToggle`, `overviewWorkspacesToggle` | `toggle`, `workspacesToggle` | Opens or closes the overview with an empty field |
| — | `open` | Opens it |
| `overviewWorkspacesClose` | `close`, `workspacesClose` | Closes it |
| `overviewClipboardToggle` | `clipboardToggle` | Opens it with the clipboard prefix typed |
| `overviewEmojiToggle` | `emojiToggle` | Opens it with the emoji prefix typed |

A right-click on the bar's [workspaces](@/docs/workspaces.md) and the [dock](@/docs/dock.md)'s last button open it
too. Opening it clears the last search, except through the clipboard and emoji shortcuts; pressing
one of those again while the overview they opened is showing closes it. Escape or a click outside
closes the overview. [Shortcuts](@/docs/shortcuts.md) and [IPC](@/docs/ipc.md) explain how to bind and call these.

## Searching

The field reads "Search, calculate or run". The symbol at its left changes shape with the prefix the
query starts with, so the kind of search shows at a glance.

Outside the clipboard and emoji prefixes, the results come in this order:

1. the math result, when the query starts with a digit or the math prefix; or the command, when it
   starts with the command prefix;
2. apps whose name matches;
3. launcher actions, when the query starts with the action prefix;
4. with `search.prefix.showDefaultActionsWithoutPrefix` on (the default), the command and the math
   result that were not already first.

| Prefix | Default | Key | Results |
|---|---|---|---|
| App | `>` | `search.prefix.app` | Apps matched against the text after the prefix |
| Action | `/` | `search.prefix.action` | Launcher actions |
| Clipboard | `;` | `search.prefix.clipboard` | The clipboard history, and nothing else |
| Emoji | `:` | `search.prefix.emojis` | Emoji, and nothing else |
| Math | `=` | `search.prefix.math` | The math result first |
| Shell command | `$` | `search.prefix.shellCommand` | The command first |

The prefixes and the options below are on the **Search** page of the [settings](@/docs/settings.md).

### Matching

Apps, emoji and clipboard entries are matched fuzzily: the letters of the query have to appear in
order, case and accents do not matter, and words separated by spaces are matched on their own. The
best matches come first, and the matched letters are underlined in the accent color.
`src/core/fuzzy.rs` implements the scoring of the fuzzysort library.

`search.sloppy` (**Use Levenshtein distance-based algorithm instead of fuzzy**) ranks by edit
distance instead. It forgives typos but handles acronyms badly, and it looks at the newest 100
clipboard entries only.

### Apps

Every desktop entry that is neither `NoDisplay` nor `Hidden` is an app. Up to four of its desktop
actions, such as "New Window", sit on its row as small buttons. An app that runs in a terminal opens
in `apps.terminal` (`kitty -1` by default) with `-e` and the app's command, each argument passed
whole. Apps start in a transient systemd scope of their own. Every app the shell starts, from the
launcher, the dock, a link or a notification, gets the systemd user manager's environment as it is at
that moment layered over the shell's own, without the variables systemd sets for the shell's service
(`NOTIFY_SOCKET`, `INVOCATION_ID`, `JOURNAL_STREAM` and the like). When the manager cannot be read, an
app gets the shell's environment alone.

Starting an app, or one of its actions, from the launcher counts a launch for it. An app's frecency
is its launch count, capped at 10, times a weight for the time since its last launch: 100 within 4
days, 70 within 14, 50 within 31, 30 within 90 and 10 beyond. The search adds up to 10 points of
frecency to the fuzzy score, or 0.1 to the Levenshtein score, so between two alike matches the app
used more and more recently comes first, while a clearly better match stays ahead. With only the app
prefix typed and the fuzzy search on, the apps are listed by frecency. The counts and last launch
times of the 200 apps with the highest frecency are kept in
`~/.local/state/proscenio/frecency.json.enc`, [encrypted](@/docs/files.md#encryption). While the keyring is
locked, the search ranks by the launches since the shell started; they are added to the stored
counts once it is unlocked.

### Math

`qalc -t` evaluates the query, without the math prefix, once no key has been typed for
`search.nonAppResultDelay` milliseconds (30 by default). The last line `qalc` prints becomes the
result, and choosing it copies it to the clipboard. Without `qalc` there is no math result.

### Commands

The command row runs the query, without the command prefix, through `bash -c`. A leading `sudo`
becomes `pkexec`, so the command asks for the password through polkit and runs as root in `/root`,
with the clean environment `pkexec` gives.

While the last word of the query is a path (`~/…`, `/…`, `./…` or any word with a `/`), the rows
after the command list the matching files and folders, folders first, up to 50; hidden ones only
when the typed name starts with a dot. Choosing one writes it into the word and keeps the overview
open.

### Actions

An action is shown while its name, with the action prefix in front, starts with the query or the
query starts with it. Whatever follows the first space is the action's argument: `/superpaste 4i`.

| Action | Does |
|---|---|
| `accentcolor` | Sets the accent color to a hex color such as `#ff6f00`, removes it with `clear`, or picks one from the screen with `hyprpicker` when given nothing |
| `dark`, `light` | Switches the color scheme, keeping the wallpaper |
| `notepad` | Opens or closes the [left sidebar](@/docs/sidebar-left.md) |
| `superpaste` | Pastes the last N clipboard entries, oldest first, by copying each and pressing Ctrl+V with `mayido`; `/superpaste 4i` pastes the last four images |
| `wallpaper` | Opens the [wallpaper selector](@/docs/wallpaper-selector.md) |
| `wipeclipboard` | Deletes the whole clipboard history and a [cliphist database](@/docs/files.md#a-cliphist-database) that has not been imported yet |

Every file in `~/.config/proscenio/actions/` whose name does not start with a dot is an action too,
named after the file without its extension. It runs as a program, so it has to be executable, and
it gets the argument's words as its arguments.

### Clipboard

The clipboard prefix lists the [clipboard history](@/docs/files.md#cache), newest first, each entry under its
position in it. A text shows its first 100 characters, which are also what a search looks at; an image
shows a preview and its dimensions, and is found by its format and size, such as `png 640x480`. The
entry that is on the clipboard carries a check mark unless it is an image. Every entry has a **Copy**
and a **Delete** button, and choosing it copies it with all its types, so formatted text stays
formatted.

Until the keyring is unlocked for the first time, the list holds only what was copied since the shell
started; the rest appears after that.

With `search.clipboardHistory.enable` off, new copies do not join the list; the entries in it can still
be copied, pasted with `superpaste` and deleted.

With `workSafety.enable.clipboard` on, and while the network's name contains one of the words in
`workSafety.triggerCondition.networkNameKeywords`, an image entry is blurred under "Image hidden"
when an entry next to it contains one of the words in `workSafety.triggerCondition.linkKeywords`.
These are the **Work safety** settings on the Privacy & Security page.

### Emoji

The emoji prefix searches the emoji listed after the `### DATA ###` line of
`~/.config/hypr/hyprland/scripts/fuzzel-emoji.sh`, one per line followed by its name. Without that
file it finds nothing. Choosing an emoji copies it.

## Keys

| Key | Does |
|---|---|
| Enter in the field | Runs the first result |
| Down in the field | Moves into the list, to the second result |
| Up and Down in the list | Move the selection; Up on the first result goes back to the field |
| Enter in the list | Runs the selected result |
| Tab | Writes the selected result's name into the field (the first one, from the field). On a path row it writes the path into the field's last word; from the field, when that word is a path, it completes the longest common prefix of the matching files |
| Shift+Delete | Deletes the selected clipboard entry |
| Any other typing | Goes to the field, wherever the selection is; Backspace and Ctrl+Backspace delete from it |
| Escape | Closes the overview |

Clicking a result runs it and closes the overview. The small buttons on a row run their own action
and leave the overview open.

## The workspace grid

The grid shows `overview.rows` × `overview.columns` workspaces, 2 × 5 by default: the group that
holds the focused workspace. With ten to a group, workspace 13 shows workspaces 11 to 20.

- Each workspace is drawn as its monitor's usable area, without what bars reserve, scaled by
  `overview.scale` (0.18 by default), with its number in the middle.
- Each window of those workspaces is drawn where it is, with a live picture and its app icon, in
  the middle with `overview.centerIcons` on (the default) or in its top-left corner. Windows on
  other monitors are dimmed.
- An outline in the secondary color marks the focused workspace and moves with the focus.
- Hovering a window shows its title and class, and `[XWayland]` for an XWayland window.

| Mouse | Does |
|---|---|
| Click on a workspace | Goes to it and closes the overview |
| Click on a window | Focuses it and closes the overview |
| Middle-click on a window | Closes the window |
| Drag a window onto another workspace | Moves it there; the focus stays where it is |
| Drag a floating window within its workspace | Moves it on screen, kept with its border inside the area the bar and other panels leave free; a fullscreen or maximized window stays put |

`overview.orderRightLeft` and `overview.orderBottomUp` number the workspaces from the right or from
the bottom. With `overview.enable` off, the overview is the search field alone.

The grid follows Hyprland's events while it is shown. Its pictures come from the same capturer as
the dock's previews, described in [The dock](@/docs/dock.md): the GPU path with a `wl_shm` fallback, at the
same rate (at most 30 frames a second per window), never the cursor. A window whose capture fails
three times in a row keeps its last picture, or none. The capturer starts when the grid shows and
stops when it hides.

## Dmenu mode

[`proscenio dmenu`](@/docs/command-line.md#dmenu) opens the overview on the focused monitor to pick a line
from a list another program supplies. The list replaces the results: it shows from the start, with
the field empty, and the grid, the prefixes and the math, command and app results are gone. The
prompt, when there is one, stands left of the field, and the placeholder replaces "Search, calculate
or run". Typing filters the list the way the emoji prefix filters emoji, fuzzily, or by Levenshtein
distance with `search.sloppy`.

Enter or a click on a row hands that row back to the caller. Enter with nothing matching hands back
the text in the field. Escape, a click outside, or opening the overview any other way cancels. A
second `proscenio dmenu` while one is open cancels the first. Dmenu mode records no app usage.

## Settings

The grid's settings are under **Multitasking › Overview** in the
[settings](@/docs/settings-multitasking.md), and the search's on the **Search** page. All of them apply at
once.

| Key in `config.toml` | Default | Setting |
|---|---|---|
| `overview.enable` | `true` | Enable |
| `overview.centerIcons` | `true` | Center icons |
| `overview.scale` | `0.18` | Scale (%) |
| `overview.rows` | `2` | Rows |
| `overview.columns` | `5` | Columns |
| `overview.orderRightLeft` | `false` | Left to right / Right to left |
| `overview.orderBottomUp` | `false` | Top-down / Bottom-up |
| `search.sloppy` | `false` | Use Levenshtein distance-based algorithm instead of fuzzy |
| `search.nonAppResultDelay` | `30` | Non-app result delay (ms) |
| `search.prefix.showDefaultActionsWithoutPrefix` | `true` | Show default actions without a prefix |
| `search.prefix.*` | see above | Prefixes |
| `search.clipboardHistory.enable` | `true` | Remember what you copy |
| `search.clipboardHistory.entryLimit` | `750` | Entries to keep |
| `search.clipboardHistory.sizeLimitMegabytes` | `256` | Size limit (MB) |
| `apps.terminal` | `kitty -1` | Terminal, on the [Apps](@/docs/settings-apps.md) page |
| `apps.closeShortcutKeptClasses` | `[]` | Apps the close shortcut leaves open, on [Apps → Games](@/docs/settings-apps.md#games) |

## How it works

The overview is one surface per monitor on the `top` layer, or the `overlay` layer while a fullscreen
window covers the monitor, namespace `proscenio:overview`, that takes the keyboard while it is open. `src/panels/overview/mod.rs` draws the field, `rows.rs` the
results, `launcher.rs` next to them builds the results, `clipboardlist.rs` holds the clipboard
history while it is listed, `entrythumbnail.rs` the image previews, `dmenu.rs` the dmenu mode, and
`grid/` draws the grid. Results are built 15 rows at a time, and more as the list scrolls toward its
end, so a list of tens of thousands of lines costs one match per keystroke and 15 rows on screen.

Opening the overview loads the app list; the emoji table and the list of clipboard entries load once
their prefix is typed, and the clipboard list is dropped when the prefix goes. Image previews are
read and decoded only for the rows on screen and just beyond it. Closing the overview drops all of
that.
