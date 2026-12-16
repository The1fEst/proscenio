---
title: Files and folders
sidebar_label: Files and folders
description: Every file and folder proscenio reads or writes, from config.toml and its state and cache to the runtime folder and the files of other programs it edits.
---

# Files and folders

proscenio keeps its own files in the XDG base directories, in a folder named `proscenio` in each.
The paths below use the defaults; `XDG_CONFIG_HOME`, `XDG_STATE_HOME`, `XDG_CACHE_HOME`,
`XDG_DATA_HOME` and `XDG_RUNTIME_DIR` move them.

| Folder | Holds |
|---|---|
| `~/.config/proscenio/` | What you write: the settings, launcher scripts, translations |
| `~/.local/state/proscenio/` | What the shell remembers: the generated colors and timers |
| `~/.cache/proscenio/` | What can be rebuilt: notification history, images, the files of updates and plugin rebuilds |
| `$XDG_RUNTIME_DIR/proscenio/` | Scratch files of the running session |
| `~/.local/share/proscenio/` | The built-in default wallpaper, once written out |

## Configuration

| Path | What |
|---|---|
| `~/.config/proscenio/config.toml` | Every setting of the shell |
| `~/.config/proscenio/actions/` | Scripts the launcher offers as actions |
| `~/.config/proscenio/translations/<code>.json` | Extra translated strings for one language |

### config.toml

The settings are TOML, nested by area. A key path such as `appearance.palette.accentColor` is the key
`accentColor` in the table `[appearance.palette]`:

```toml
# My settings
[bar]
bottom = true

[appearance.palette]
type = "scheme-content"
accentColor = "#8caaee" # a soft violet
```

A missing key means its default, and a missing file means every default; the settings window adds a
key only when you change it. It writes one key at a time and leaves the rest of the file as it is,
comments, order and spacing included. A changed value keeps the comment after it on its line, and a
table that does not exist yet is added at the end of the file. Each write goes to
`config.toml.tmp` first and replaces `config.toml` in one rename, so a reader never sees half a file.

The shell watches the file: when you edit it by hand, the panels on each monitor rebuild the parts
whose keys changed, without a restart.

### Launcher actions

Each file in `~/.config/proscenio/actions/` whose name does not start with `.` becomes a launcher
action named after the file without its extension: `backup.sh` is the action `backup`. Type the action
prefix, `/` unless `search.prefix.action` says otherwise, then the name and any words, and the file
runs with those words as its arguments. It has to be executable.

### Translations

The interface language is `language.ui`, or the session's locale when that is `auto`, the default. The
strings for a language come from the catalog built into the binary. A file named after the language
code, such as `~/.config/proscenio/translations/de_DE.json`, adds strings the catalog lacks: one JSON
object mapping each English string to its translation, or a count string's English plural to an
array of its plural forms. Where both have a string, the catalog's wins.

## State

| Path | What |
|---|---|
| `~/.local/state/proscenio/generated/` | The colors generated from the wallpaper; see [Colors from the wallpaper](colors.md) |
| `~/.local/state/proscenio/states.json` | Timers and the stopwatch, the idle inhibitor and its end, the end of a timed Do Not Disturb, the calendar's last tab, the remembered screenshot region, whether the missing keyring service has been reported, and the Hyprland instance proscenio last ran in |
| `~/.local/state/proscenio/notification-apps.json.enc` | The names of the apps that have sent notifications, [encrypted](#encryption) |
| `~/.local/state/proscenio/location.json.enc` | The last position GeoClue gave, [encrypted](#encryption); see [Displays](settings-displays.md#night-light) |
| `~/.local/state/proscenio/frecency.json.enc` | How often and when each app was last started from the launcher, [encrypted](#encryption); see [Apps](overview.md#apps) |
| `~/.local/state/proscenio/notes/` | The notepad's notes, one `<id>.txt.enc` each, and `index.json.enc` with their order and the open tab, [encrypted](#encryption); see [Left sidebar](sidebar-left.md#what-is-kept) |
| `~/.local/state/proscenio/shaders/<filter>.frag` | The color filter shaders the accessibility settings hand to Hyprland's `decoration:screen_shader` |
| `~/.local/state/proscenio/dotfiles.toml` | Written by a dotfiles installer, not by the shell: the registration of a dotfiles repository; see [Registering dotfiles](settings-system.md#registering-dotfiles) |
| `~/.local/state/proscenio/first_run.txt` | Present once the welcome window has been shown |
| `~/.local/state/proscenio/defaults_applied.txt` | Present once the first-run defaults have been applied |
| `~/.local/state/proscenio/launcher-focus.log` | Written only when `PROSCENIO_FOCUS_LOG=1` is set in the shell's environment: one line per shell start and one multi-line report whenever the open launcher does not get or loses the keyboard focus, with the events around it; past 1 MiB it moves to `launcher-focus.log.1` |

At start, a missing `first_run.txt` opens the [welcome window](first-run.md) and writes the file;
when `defaults_applied.txt` is missing too, the first-run defaults are applied first. Deleting
`first_run.txt` alone brings the welcome window back on the next start without applying the defaults
again.

The files in `generated/`:

| File | Contents |
|---|---|
| `colors.json` | The shell's palette |
| `color.txt` | The source color of the palette |
| `wallpaper/path.txt` | The image the palette came from |
| `scheme.txt` | The scheme type of the last color run, such as `scheme-tonal-spot` |
| `material_colors.scss` | The palette as SCSS variables, with the terminal colors and `$darkmode` |
| `terminal/kitty-theme.conf` | A kitty color theme |
| `terminal/sequences.txt` | Escape sequences that recolor a running terminal |

## Cache

| Path | What |
|---|---|
| `~/.cache/proscenio/notifications.json.enc` | The notification history, at most 50 notifications, [encrypted](#encryption) |
| `~/.cache/proscenio/notifications/<id>-<n>.png.enc` | Images that notifications send as raw pixels, [encrypted](#encryption), `<n>` being the number of the image request that wrote it, removed with the notification or when a newer image replaces it |
| `~/.cache/proscenio/clipboard/` | The clipboard history, [encrypted](#encryption): one `<id>.enc` per copy with all its types, `<id>.thumbnail.enc` for an image, and `index.json.enc`. It holds at most 750 copies and 256 MiB unless the [Search page](settings.md#the-search-page) says otherwise, and the oldest are removed first; a type that would take a copy past 64 MiB, or past the size limit when that is lower, is left out. Copies a password manager marks as secret are not read, and with `search.clipboardHistory.enable` off no copy is. Clearing the history also deletes its [renamed files](#a-lost-key) and a [cliphist database](#a-cliphist-database) |
| `~/.cache/proscenio/clipboard-held/` | Copies made while the keyring is locked and `search.clipboardHistory.enable` is on, at most 50 and 64 MiB and never more than `clipboard/` may hold, encrypted with a key that only the running shell has. They move to `clipboard/` once the keyring is unlocked, and are lost when the shell exits before that |
| `~/.cache/proscenio/package/` | The shell's own update: the downloaded `PKGBUILD`, the build and the built `*.pkg.tar.*` packages with their `.sig` files. At each shell start, all but the two most recently built packages of each package name are removed with their signatures; files that are not named like a package stay |
| `~/.cache/proscenio/pacman/` | The package databases the update check downloads, so that it needs no root; refreshed by each check and never removed |
| `~/.cache/proscenio/shell.git/` | A bare mirror of the proscenio repository that lists the commits an update brings; fetched by each check and never removed |
| `~/.cache/proscenio/dotfiles/` | The build of a registered dotfiles package: `build/`, `sources/` and `packages/`. At each shell start, `packages/` is trimmed like `package/`; the rest is kept for the next build |
| `~/.cache/proscenio/hyprpm-tools/` | The `PATH` of a Hyprland plugin rebuild: a symbolic link to every program in `/usr/bin` but `sudo`, `doas` and `run0`, made before the rebuild and removed when it ends, successfully or not |
| `~/.cache/thumbnails/<size>/<md5>.png` | Wallpaper thumbnails, in the shared freedesktop thumbnail cache (`normal`, `large`, `x-large`, `xx-large`) |

## Encryption

The shell encrypts the personal files it writes: the notes, the notification history, the images
notifications send, the list of apps that have sent notifications, the launcher's statistics, the
last known position, and the clipboard history. Their names end in `.enc`.

This protects the files on the disk: a stolen disk, a backup or another system booted on the machine
shows none of their contents. It does not protect them from programs running as the same user, which
can ask the keyring for the key just as the shell does.

Everything else is plain: `config.toml`, the generated colors, `states.json`, and the runtime files,
which are in memory and go with the session. Album art is not stored at all.

### The key

The key is a random 256-bit key in the default collection of the keyring, the Secret Service
`org.freedesktop.secrets` that GNOME Keyring or oo7 provides, for example. Its item is labeled
`proscenio file encryption key` and has the attributes `application=proscenio` and
`purpose=file-encryption`.
The shell creates it when there is none, and never writes it anywhere else.

What the shell does depends on the keyring:

| Keyring | Files |
|---|---|
| Unlocked | Read and written encrypted. Once open, they stay open until the shell exits, even when the keyring is locked again |
| Locked, or not answering | Neither read nor written, except for `clipboard-held/`, which takes new copies of the clipboard history under a temporary key. The shell does not ask for the keyring's password. New notifications are kept in memory, the launcher ranks the apps without the stored counts, schedules that follow the sun use their fixed times until GeoClue answers or the keyring is unlocked, and the notes cannot be edited. Once the keyring is unlocked, the stored history returns under the new notifications, and the launches since the start are added to the stored counts |
| No keyring service, running or startable | Written as plain files, under the names above without `.enc`. A notification says so the first time, and the notepad shows it under the editor. Encrypted files from before stay as they are |

**Settings › Privacy & Security** shows the current state under
[Shell data](settings-system.md#shell-data).

Opening the encrypted files never brings up a dialog: one the keyring asks for is dismissed. A
keyring without a default collection, or one that asks for a confirmation before it stores or hands
out the key, counts as locked until that is settled in the keyring's own program.

When a keyring becomes available, the plain files are encrypted: each one is written encrypted, read
back and compared, and only then deleted. Where an encrypted file of the same name exists, the two
are merged; of two positions, the plain one is kept. Plain copies of the clipboard history join the
encrypted ones instead, without being read back; of two equal copies only the newer stays.

### A cliphist database

When the shell starts and finds a database of [cliphist](https://github.com/sentriz/cliphist), which
holds copies as plain text, it moves them into the clipboard history and deletes the database. The
path is the one `cliphist version` prints, normally `~/.cache/cliphist/db`; without the program it is
`$CLIPHIST_DB_PATH` or that default.

- The import waits until the keyring is unlocked and the config has been read, runs in the background
  and needs `cliphist` to be installed. Without a keyring service the database stays as it is.
- It runs whether `search.clipboardHistory.enable` is on or off.
- The entries join below the copies already in the history, in their order. UTF-8 text is offered as
  plain text, anything else as the type its content looks like, such as `image/png`.
- From the newest to the oldest, each entry that fits what the limits leave free is taken, and the
  others are dropped with the database. No copy already in the history makes room for them, and an
  equal one keeps its place.
- Each entry is written, read back from the disk, decrypted and compared with what `cliphist` gave.
  The database is deleted once all of them are stored, the keyring still hands out the key, and the
  database has not changed since it was listed; copies added in the meantime join below the others
  before that.
- After any error the database stays, the reason is in the shell's log, and the next start tries again
  without storing an entry twice.
- Clearing the history deletes the database too and stops an import that is running.

### A lost key

Without the key, the files cannot be read by anyone. When the keyring is unlocked and holds no key,
the shell renames the encrypted files to `<name>.enc.unreadable`, or `.enc.unreadable-2` and so on
when that name is taken, shows a notification, creates a new key and starts empty. While another
collection of the keyring is locked, the key may be in it, and the shell waits instead. A single
file that is damaged or was exchanged for another is renamed the same way. No file that cannot be
decrypted is overwritten or deleted, except that clearing the clipboard history deletes the renamed
files of that history. The shell does not read the renamed files again: to use them after restoring
the old key, close the shell, remove the new key from the keyring, move away the `.enc` files
written with it, and take `.unreadable` off the names.

### File format

| Bytes | Content |
|---|---|
| 0–7 | `PROSCENC` |
| 8 | The format version, 1 |
| 9–16 | The key's ID, derived from its SHA-256, which tells a damaged file from one of another key |
| 17–40 | The nonce, random for every write |
| 41– | The encrypted data: the SHA-256 of the plain file it was converted from, or zeros, then the contents |
| last 16 | The Poly1305 tag |

The cipher is XChaCha20-Poly1305. The header and the path of the file relative to its folder, such
as `state/notes/3.txt` or `cache/notifications.json`, are authenticated with it, so a file changed
or moved under another name is refused. Files have the mode 0600 and the folders `notes/`,
`notifications/`, `clipboard/` and `clipboard-held/` 0700, and every write goes to a `.tmp` file beside
the target first and replaces it in one rename.

The copies in `clipboard/` and `clipboard-held/` have the format version 2, which is written and
read in chunks, so that a large one is never in memory whole. Numbers are little-endian unless
noted:

| Part | Content |
|---|---|
| 17 bytes | `PROSCENC`, the version 2 and the key's ID |
| One segment for each distinct content of the copy | A random 19-byte nonce prefix, then chunks of 64 KiB, the last one shorter, each followed by its 16-byte Poly1305 tag |
| The metadata segment | The same, holding JSON: the copy's types, size, time and digest, the first 100 characters of a text, the dimensions of an image, and where each segment starts |
| 8 bytes | The offset of the metadata segment |

The nonce of a chunk is the segment's prefix, the number of the chunk as a big-endian 32-bit integer
and a byte that is 1 for the last chunk. The header, the path of the file and the number of the
segment are authenticated with every chunk, so chunks or files that were swapped, reordered or cut
off are refused, and a chunk is handed to the program that pastes only after it was authenticated.

## Runtime

These last only as long as the session; most are removed as soon as their job is done.

| Path | What |
|---|---|
| `$XDG_RUNTIME_DIR/proscenio/screenshot/image-<monitor>` | A monitor's full capture while a region is being chosen |
| `$XDG_RUNTIME_DIR/proscenio/clipboard/<id>` | A copied image while its thumbnail is made, for the clipboard history described under [Cache](#cache) |
| `$XDG_RUNTIME_DIR/proscenio/clipboard-entry` | The Hyprland instance and the ID of the last copy in that history, which a restarted shell offers again in the same session while `search.clipboardHistory.enable` is on |
| `$XDG_RUNTIME_DIR/proscenio/encryption.lock` | Locked while the shell creates its [encryption key](#encryption), so that only one is created |
| `$XDG_RUNTIME_DIR/proscenio/cava.conf` | The `cava` config behind the media controls' audio wave |
| `$XDG_RUNTIME_DIR/proscenio/micgate.png` | The icon of the microphone notification |
| `$XDG_RUNTIME_DIR/proscenio/face.png` | A user picture cropped to a square before the account takes it |
| `$XDG_RUNTIME_DIR/proscenio/autostarted` | Present once the autostart entries have run in this session |
| `$XDG_RUNTIME_DIR/proscenio-capture-<pid>-<n>` | Scratch memory for window and screen captures, deleted the moment it is opened |

## Data

`~/.local/share/proscenio/default_wallpaper.jpg` is the default wallpaper built into the binary,
written out the first time it is needed.

`/var/lib/proscenio/greeter/<user>/`, where the [login screen](login-screen.md#appearance) is set up,
holds what that screen shows of the user: a picture of the wallpaper, the colors and some settings.
Every account can read it. `/var/lib/proscenio/greeter-state/` is the home of the login screen:
the account that logged in last, the Hyprland settings of the selected user and caches.

## What proscenio saves for you

| What | Where |
|---|---|
| Screenshots | `screenshot-<date>_<time>.png` in `screenSnip.savePath`, when `screenSnip.save` is on and the path is set; otherwise a copied screenshot only goes to the clipboard |
| Recordings | `recording_<date>_<time>.mp4` in `screenRecord.savePath`, else the XDG Videos folder |

## Files of other programs

proscenio also reads and writes files that belong to other programs. The settings window writes
them when the matching setting changes; `proscenio switchwall` writes the color files and the video
wallpaper files when it runs.

| Path | What proscenio does with it |
|---|---|
| `~/.config/hypr/settings/<area>.lua` | Writes Hyprland options, monitor, window and workspace rules, the workspace number and arrow binds, the lock key binds, the binds of the shell's own keys and shortcuts, one file per area; see [Hyprland](hyprland.md) |
| `~/.config/hypr/settings.lua` | If present at start, moves its statements into the area files and renames it `settings.lua.bak` |
| `~/.config/hypr/hyprland/general.lua` | Reads the gestures defined there, to list them as defaults |
| `~/.config/hypr/hyprland/scripts/fuzzel-emoji.sh` | Reads the launcher's emoji list, the lines after `### DATA ###` |
| `~/.config/hypr/hypridle.conf` | Writes the idle timeouts |
| `~/.config/hypr/settings/hyprlock.conf` | Writes `$clock_text` as `$TIME12` or `$TIME` from `time.format`, at start and whenever it changes, for `hyprlock.conf` to source |
| `~/.config/hypr/hyprland/colors.lua`, `~/.config/hypr/hyprlock/colors.conf`, `~/.config/hypr/hyprtoolkit.conf` | Writes the palette's colors for Hyprland, hyprlock and hyprtoolkit; see [Colors](colors.md#app-color-files) |
| `~/.config/hypr/custom/scripts/__restore_video_wallpaper.sh` | Writes a script that replays a video wallpaper |
| `~/.config/hypr/custom/scripts/mpvpaper_thumbnails/` | Stores the first frame of each video wallpaper |
| `~/.config/kdeglobals` | Writes Qt colors, fonts, the icon theme and the widget style; the shell takes its own icon theme from `[Icons]` `Theme` and follows it |
| `~/.local/share/color-schemes/MaterialYou{Light,Dark}.colors` | Writes the two Qt color schemes |
| `~/.config/gtk-3.0/settings.ini`, `~/.config/gtk-4.0/settings.ini` | Writes the GTK theme, icon theme, cursor and font |
| `~/.config/gtk-3.0/gtk.css`, `~/.config/gtk-4.0/gtk.css` | Writes the palette's colors as GTK named colors |
| `~/.config/fuzzel/fuzzel_theme.ini` | Writes fuzzel's colors |
| `~/.icons/default/index.theme` | Writes the cursor theme as `Inherits` |
| `~/.config/autostart/*.desktop` | Adds, removes, enables and disables autostart entries, and starts the enabled ones once per session |
| `~/.config/mimeapps.list` | Writes the default apps |
| `~/.config/kioslaverc` | Writes the proxy |
| `~/.config/<editor>/User/settings.json` | Writes `material-code.primaryColor` for VS Code and its forks |

The mode, the GTK theme, fonts, the icon theme and the cursor also go to `org.gnome.desktop.interface`
in GSettings.

The settings that change the system run `proscenio` as root through `pkexec` and touch system files;
[Command line](command-line.md) lists them:

| Path | Command |
|---|---|
| `/etc/ufw/` | `firewall`, through `ufw` |
| `/etc/systemd/logind.conf.d/50-proscenio.conf` | `power-settings button` |
| `/sys/class/power_supply/BAT*/charge_control_end_threshold`, `/etc/tmpfiles.d/proscenio-charge-limit.conf` | `power-settings charge-limit` |
| `/etc/locale.gen`, and the system locale through `localectl` | `set-system-locale` |

Everything else the shell shows, such as icons, the default wallpaper, the terminal and app color
templates and the `cava` config, is built into the binary.
