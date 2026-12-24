+++
title = "System settings"
description = "The Notifications, Privacy & Security and System pages, with their subpages for screenshots, language, date and time, users, autostart, updates, the About page, the shell's services and advanced options."
+++

These settings span three pages of the settings window and their subpages:

| Page | Subpages |
|---|---|
| Notifications | |
| Privacy & Security | Screen Lock, Screenshots & Recording, Input Permissions |
| System | Region & Language, Date & Time, Calendars, Users, Autostart, Updates, About, Services, Advanced |

Controls bound to the shell's config write `~/.config/proscenio/config.toml`. Its keys below are
dotted TOML paths, so `notifications.timeout` is the `timeout` key of the `[notifications]` table.
The rest talk to system services over D-Bus or edit files of their own, as each section says.

## Notifications

![The Notifications page with Do not disturb, the popup settings and the Applications row](/img/screenshots/settings-notifications.webp)

| Control | Key | Default | Range |
|---|---|---|---|
| Do not disturb | `notifications.silent` | off | |
| Hide popups while sharing the screen | `notifications.hideWhileSharing` | on | |
| Stays on screen for (ms) | `notifications.timeout` | 7000 | 1000–60000, in steps of 1000 |
| Always on one display | `notifications.forceMonitor.enable` | off | |
| The display, under Placement | `notifications.forceMonitor.name` | | a monitor's connector name |
| Stays on screen for (ms), under On-screen display | `osd.timeout` | 1000 | 100–3000, in steps of 100 |
| Caps Lock, under On-screen display | `osd.capsLock` | on | |
| Num Lock, under On-screen display | `osd.numLock` | on | |
| Keyboard layout, under On-screen display | `osd.keyboardLayout` | on | |
| Microphone, under On-screen display | `osd.microphone` | on | |
| Audio output, under On-screen display | `osd.audioOutput` | on | |
| Power Profile, under On-screen display | `osd.powerProfile` | on | |

**Do not disturb** is the notification server's own switch: notifications still arrive and are kept
in the sidebar, but none pops up. **Hide popups while sharing the screen** does the same while an app
shares or records the screen. The time on screen applies to notifications that do not ask for a
time of their own. The display box lists the monitors as "model (connector)", is live only while
**Always on one display** is on, and follows monitors being plugged in and out. See
[Notifications](@/docs/notifications.md) and the [on-screen display](@/docs/osd.md).

### Applications

The **Applications** section holds one link row, **Every app**, that opens the **Applications**
subpage. Every application that has sent a notification gets a card there with its icon, its name,
an urgency choice and three switches. The server remembers each application name it has seen in
`~/.local/state/proscenio/notification-apps.json.enc`, [encrypted](@/docs/files.md#encryption), and a new
name adds its card to the open subpage. Until then the subpage reads "Apps show up here once they
have sent a notification".

| Switch | Off adds the app name to | Effect |
|---|---|---|
| Pop up | `notifications.quietApps` | its notifications go to the sidebar without a popup |
| Keep | `notifications.forgottenApps` | its notifications count as transient and go once their popup ends |
| Sound | `notifications.silentApps` | its notifications play no sound |

With Pop up and Keep both off, the app's notifications are not kept at all.

The urgency choice, Default, Low, Normal or Critical urgency, is stored in `notifications.appUrgency`
and replaces the urgency the app asks for. See [Notifications](@/docs/notifications.md#per-app-rules).

## Privacy & Security {#privacy--security}

**System** holds three link rows: **Screen Lock**, the settings of the [lock screen](@/docs/lock.md),
described on [Power and screen lock](@/docs/settings-power.md), **Screenshots & Recording** and **Input Permissions**.

### Shell data

One row shows how the shell's personal files are stored, such as the notes and the notification
history. It follows the keyring until the encrypted files are open, and then stays the same until
the shell exits. There is nothing to set.

| Text | Meaning |
|---|---|
| Encrypted with the key in your keyring | The files are read and written encrypted. A plain file that could not be converted stays plain until the next start of the shell, which tries again |
| Waiting for the keyring to be unlocked | The keyring is locked or does not answer, or the encrypted files could not be opened, which the shell prints to its log. The files are neither read nor written, except for [new copies of the clipboard history](@/docs/files.md#encryption) |
| Not encrypted, because there is no keyring service | The files are written as plain files |

[Encryption](@/docs/files.md#encryption) lists the files and describes each state.

### Work safety

| Control | Key | Default |
|---|---|---|
| Hide clipboard images copied from sussy sources | `workSafety.enable.clipboard` | off |
| Hide sussy/anime wallpapers | `workSafety.enable.wallpaper` | off |
| Network names, under Trigger keywords | `workSafety.triggerCondition.networkNameKeywords` | a built-in list, such as `cafe`, `eduroam`, `guest` and `public` |
| File names | `workSafety.triggerCondition.fileKeywords` | a built-in list |
| Links | `workSafety.triggerCondition.linkKeywords` | a built-in list |

The keyword fields are comma-separated. Work safety only acts on a network whose name holds a
network keyword:

- the wallpaper hides when its switch is on, the wallpaper is an image rather than a video, and its
  path holds a file keyword;
- in the launcher's clipboard results, an image is blurred when its switch is on and the entry just
  before or after it holds a link keyword.

### Screenshots & Recording {#screenshots--recording}

Notices name the missing programs: `grim`, `magick`, `wl-copy` and `satty` for screenshots and the
snip actions, `wf-recorder` and `slurp` for recording.

| Subsection | Control | Key | Default | Range |
|---|---|---|---|---|
| Screenshots | Also save to a file | `screenSnip.save` | on | |
| Screenshots | Folder | `screenSnip.savePath` | | live only while saving |
| Screenshots | Notify after a screenshot | `screenSnip.notify` | on | |
| Screen recordings | Folder | `screenRecord.savePath` | the XDG Videos folder | |
| Region selector | Include the pointer | `regionSelector.showPointer` | on | |
| Region selector | Open in the last used mode | `regionSelector.rememberMode` | off | |
| Hint target regions | Windows | `regionSelector.targetRegions.windows` | on | |
| Hint target regions | Layers | `regionSelector.targetRegions.layers` | off | |
| Hint target regions | Show region labels | `regionSelector.targetRegions.showLabel` | off | |
| Hint target regions | Hint opacity (%) | `regionSelector.targetRegions.opacity` | 30 %, stored as 0.3 | 0–100 %, in steps of 5 |
| Hint target regions | Selection padding | `regionSelector.targetRegions.selectionPadding` | 5 | 0–50 |
| Rectangular selection | Show aim lines | `regionSelector.rect.showAimLines` | on | |
| Circle selection | Stroke width | `regionSelector.circle.strokeWidth` | 6 | 1–20 |
| Circle selection | Padding | `regionSelector.circle.padding` | 10 | 0–100, in steps of 5 |

A screenshot always goes to the clipboard; **Also save to a file** keeps a file in the folder as
well. The region selector is the one screen snipping uses; see
[Region selector](@/docs/region-selector.md).

### Input Permissions

The page manages `mayido`, the daemon that lets programs type and click only with permission. Every
change runs the `mayido` command. A notice names `mayido` when it is missing, and the page holds
nothing else then. Failures show in red at the top of the page: `The mayido daemon is not running`
when the daemon is stopped, and `mayido refused the change` with the daemon's reason when it
refuses, for example a loosened rule while the session is locked.

The page holds the prompt window controls and two link rows, **App rules** (`inputrules`) and
**Event log** (`inputlog`), which open subpages. The notice and the failures show on all three pages.

| Page | Section | Control | Effect |
|---|---|---|---|
| Input Permissions | Prompt window | Position | One of the nine anchors, such as Top right |
| Input Permissions | Prompt window | Horizontal gap, Vertical gap | 0–2000 px in steps of 4 |
| App rules | Live grants | one card per grant | The process, its pid and how long it lasts: time left, until the session closes or until the process exits |
| App rules | Live grants | Revoke all | `mayido revoke --all` |
| App rules | App rules | Refresh | Reloads the rules and the live grants |
| App rules | App rules | Rule duration | Until changed, 10 minutes, 30 minutes, 1 hour, 8 hours or 1 day; applies to the next Allow, Deny or Ask |
| App rules | App rules | Add a rule | An app's file name or program path, then Allow, Deny or Ask |
| App rules | App rules | one card per rule | Allow, Deny or Ask runs `mayido set`; the delete button runs `mayido forget`; a rule that expires shows the time left |
| Event log | | | The last 50 events of `mayido watch`, newest first |

The prompt controls stay disabled until the position has loaded. The rules and grants load when
**App rules** is shown and again after every change and every grant or revoke event. The prompt
position is the one `mayido prompt position` prints and stores in `~/.config/mayido/prompt.json`.

One `mayido watch` process and one event log serve all three pages. The process starts when the
first of them is shown and keeps running while moving between them, so the log is filled when
**Event log** opens. It stops when settings opens another page or closes, and the log starts empty
the next time.

## System

![The System page with link rows for region, date and time, users, autostart, updates and the shell's services](/img/screenshots/settings-system.webp)

The page is link rows to its subpages: **Region & Language**, **Date & Time**, **Calendars**,
**Users**, whose second line is the account's name from AccountsService, **Autostart**,
**Updates**, **Optional features** and **About**, then, under **The shell itself**, **Services** and
**Advanced**.

### Region & Language {#region--language}

**Language** offers **Auto (System)** and every bundled translation, each by its own name and code,
such as "Русский (ru_RU)". The choice is stored in `language.ui`, `auto` or the code.

Choosing a language other than Auto also makes it the system language, unless it already is: the
shell runs `pkexec proscenio set-system-locale <locale>`, which enables the locale in
`/etc/locale.gen`, runs `locale-gen` and sets `LANG` with `localectl set-locale`. The polkit policy
from [Building and installing](@/docs/installing.md) covers it. Since the interface is translated once at
start, the shell then restarts and reopens the settings on this subpage.

### Date & Time {#date--time}

The **Date & Time** section works through systemd's `timedated` (`org.freedesktop.timedate1`) and
follows its property changes:

| Control | What it does |
|---|---|
| the current date and time | the local time, updated every second |
| Set the time automatically | calls `SetNTP`; disabled when `CanNTP` is false. While on, a line says "Synchronized with a time server" or "Not synchronized yet" |
| Time zone | shows the zone and its UTC offset; opens a dialog of every zone `ListTimezones` gives, each with its current offset, with a search field that keeps the zones holding every typed word. Picking one calls `SetTimezone` |
| Set the time | shown while the time is not set automatically: a date (YYYY-MM-DD) and a time (HH:MM, or HH:MM:SS) filled with the moment the page opened, and **Set**, which first fills a field the user has not edited with the current moment, reads them in the current zone and calls `SetTime` |
| Hardware clock keeps local time | calls `SetLocalRTC`; for a computer that also runs Windows, whose clock otherwise comes up hours off |

The error of the last call shows under them. Each call lets polkit ask for a password.

| Section | Control | Key | Default | Range |
|---|---|---|---|---|
| Time Format | 24h, 12h am/pm or 12h AM/PM | `time.format` | `hh:mm` (24h) | `hh:mm`, `h:mm ap`, `h:mm AP` |
| Clock & Calendar | Seconds | `time.secondPrecision` | off | |
| Clock & Calendar | Calendar events | `time.calendarEvents` | on | |
| Date formats | Date | `time.dateFormat` | `ddd, dd/MM` | |
| Date formats | Short date | `time.shortDateFormat` | `dd/MM` | |
| Date formats | Date with year | `time.dateWithYearFormat` | `dd/MM/yyyy` | |
| Pomodoro | Focus (min) | `time.pomodoro.focus` | 25 min, stored as 1500 s | 1–180 min, in steps of 5 |
| Pomodoro | Break (min) | `time.pomodoro.breakTime` | 5 min, stored as 300 s | 1–60 min |
| Pomodoro | Long break (min) | `time.pomodoro.longBreak` | 15 min, stored as 900 s | 1–120 min, in steps of 5 |
| Pomodoro | Cycles before long break | `time.pomodoro.cyclesBeforeLongBreak` | 4 | 1–12 |

The time format also sets the clock of `hyprlock`. The shell keeps
`~/.config/hypr/settings/hyprlock.conf` holding only `$clock_text = $TIME12` for a 12-hour format,
one with `AP`, `ap` or `A` in it, or `$clock_text = $TIME` otherwise. It writes the file when it
starts and whenever `time.format` changes, from this page or by hand in `config.toml`, and only when
the text differs. A `hyprlock.conf` that sources this file and shows `$clock_text` in its clock
label follows the setting. **Seconds** makes the shell's clocks show
seconds. The time and date formats use Qt's date and time notation, where `ddd` is the short weekday,
`dd` the day, `MMM` the short month name, `yyyy` the year, `hh` and `mm` the hour and minute, and
`AP` or `ap` the AM/PM marker.

### Calendars

The page manages the calendars of [Evolution Data Server](@/docs/installing.md) (EDS) over D-Bus
(`org.gnome.evolution.dataserver.Sources5`), the store the [calendar panel](@/docs/calendar.md#events)
reads its events from. Without EDS a notice says it is not available, and nothing else works. The
list follows the registry: calendars added, changed or removed by anything show up at once.

Each calendar is a card with a swatch in its color, its name, its kind (**Local**, **Web**,
CalDAV, **Contacts**, **Weather**, or the backend's own name) and a switch. The switch is the
calendar's `Selected` key: with it off, the calendar's events stay out of the calendar panel. It is
written back through the source's `Source.Writable` `Write` method, changing only that line of the
source's key file; a calendar EDS does not let the shell write has the switch disabled. Calendars
come in the order of their `Order` key, then by name.

A calendar EDS allows removing has a **−** button, which asks for confirmation and then calls
`Source.Removable` `Remove`. The built-in personal calendar and the birthdays calendar have no such
button.

**Add web calendar…**, a button in the header of the section above the list, asks for a name and an
address and creates a read-only calendar through `SourceManager` `CreateSources`. The address starts
with `https://`, `http://`, `webcal://` (fetched over HTTP) or `webcals://` (over HTTPS). For Google
Calendar, use the *secret address in iCal format* from the calendar's settings. Addresses with a
username or password are refused. The new source is a `webcal` backend calendar under the
`webcal-stub` parent, selected, with the first color of the palette that no calendar uses yet,
refreshed every 30 minutes and kept for offline use. The address is stored split the way EDS stores
it: host, port, `[Security]` method (`tls` for HTTPS), path and query.

### Users

The **Account** section works through AccountsService (`org.freedesktop.Accounts`); without it, a
notice says the name, email and picture can be neither read nor changed.

- The header shows the account's picture, cropped to a square, or a person symbol; its name; and
  "username · Administrator" or "username · Standard".
- **Choose picture…** asks `kdialog` for a PNG, JPEG or WebP picture in the Pictures folder. The
  picture is scaled and cropped to a 256 px square, saved as
  `$XDG_RUNTIME_DIR/proscenio/face.png` and handed to `SetIconFile`. The button is disabled without
  `kdialog`. **Remove picture** sets an empty picture. A refusal shows under the buttons.
- **Name** and **Email address** are written with `SetRealName` and `SetEmail` when editing
  finishes; the name field shows the username while the name is empty.
- **Change password…** opens a form for the current password, the new one and its repeat. **Change
  password** is live once all three are filled and the two new ones match. It feeds the three answers
  to `passwd` under the C locale; success closes and clears the form, and a failure shows "The
  current password is not correct" or `passwd`'s own complaint. When the login password was changed
  but an [encrypted home](@/docs/encrypted-home.md) may still have the previous one, the form closes and the
  warning shows under the button until the form is opened again or the page is left. When the page
  was left before `passwd` finished, the warning comes as a notification.

While AccountsService runs, two more sections follow.

**Other users** lists the accounts `ListCachedUsers` gives, apart from the current one, or says
"Nobody else has an account here". Each card shows the name over the username, adding "password
asked at first login" while the account has no password yet, and holds:

| Control | Call |
|---|---|
| Administrator | `SetAccountType` |
| Set password… | a dialog for a new password and its repeat; the password is hashed with libxcrypt's default method and passed to `SetPassword` |
| Delete account… | a dialog, **Delete NAME?**, with Cancel, **Keep files** and **Delete files**, which call `DeleteUser` and keep or remove the home folder |

A line under the list reports the last outcome, in the error color for a failure.

**Add a user** takes a full name; a user name, filled from the first word of the full name until it
is typed into; the account type, Standard or Administrator; and a password with its repeat. A user
name is up to 32 lower-case letters, digits, `-` and `_`, and starts with a letter or `_`. **Add
user** calls `CreateUser`, then `SetPassword`; with both password fields empty it calls
`SetPasswordMode` instead, so the password is chosen at the first login. It reads "Adding…"
meanwhile and clears the form on success; whatever blocks it shows under it.

Every AccountsService call lets polkit ask for a password.

### Autostart

**Starts with the session** has the two add buttons on top and, below them, one card per `.desktop`
file in `~/.config/autostart`, by name, with its icon (or a terminal symbol), its `Exec` line, a
switch and a remove button. While there are none it reads "Nothing starts with the session yet".

- The switch writes `Hidden`, and `X-GNOME-Autostart-enabled` where the file has it. An entry counts
  as enabled unless `Hidden` is true or `X-GNOME-Autostart-enabled` is false.
- Remove deletes the file.
- **Add application…** opens a list of the installed applications and copies the chosen one's
  desktop file into the folder, enabled.
- **Add command…** asks for a name and a command, and writes a `.desktop` file with `Type`, `Name`
  and `Exec`. The file is named after the name in lower-case letters, digits and dashes (`command`
  when nothing is left), with `-2`, `-3` and so on when the name is taken.

Errors show between the buttons and the list.

The shell starts the enabled entries itself, once per session. When it starts, unless
`$XDG_RUNTIME_DIR/proscenio/autostarted` exists, it creates that file and launches each enabled
entry whose `OnlyShowIn` and `NotShowIn` allow `XDG_CURRENT_DESKTOP` and whose `TryExec`, if any, is
on `PATH`. The runtime folder is emptied at logout, so restarting the shell starts nothing twice.
`/etc/xdg/autostart` is not read.

### Updates

![The Updates subpage with the System section's pending packages and the Shell section's commits](/img/screenshots/settings-system-updates.webp)

Two sections show what is pending. Each has one button beside its title: **Update** when there is
something to install, otherwise **Check now**, which counts that section's part again, the way the
[sidebar](@/docs/sidebar.md#updates) describes: the pending packages under System, the commits the shell is
behind under Shell. While a
section's check runs, a loading indicator turns beside its title and its **Check now** is
unavailable, System's also while a system update runs.

| Section | Row under the title | Update runs |
|---|---|---|
| System | **Packages**: how many packages can be upgraded, from the repositories, from AUR and, with Flatpak installed, from Flatpak; when part of the last check failed, the count it did find, if any, and **Could not check for updates** | `/usr/lib/proscenio/proscenio-packages plan ~/.cache/proscenio/pacman` lists the upgrade without a password; after the list is confirmed, `pkexec /usr/lib/proscenio/proscenio-packages session` upgrades the repositories through libalpm (see below); then, when AUR packages are pending, `paru -Sa` or `yay -Sa` with the names of the AUR packages listed, without questions, `--noconfirm` and no PKGBUILD review, with `proscenio-packages` in place of `sudo`; then, when Flatpak updates are pending, `flatpak update --noninteractive --assumeyes --user` and `flatpak update --noninteractive --assumeyes --system`, each only when its installation has an update, as the user (see below) |
| Shell | **Commits**: how many commits `main` is ahead | after the commits are listed and confirmed, downloads `packaging/PKGBUILD` from `main` into `~/.cache/proscenio/package`, builds and installs it with `makepkg -Afsi --noconfirm` in a root session of `proscenio-packages`, building in `~/.cache/proscenio/package/build`, which is kept so that the next update reuses the compiled dependencies; the build starts over when `Cargo.lock`, the Rust compiler or `RUSTFLAGS` differ from the last build, then restarts `proscenio.service`; at each shell start, `~/.cache/proscenio/package` keeps the two most recently built packages |

The **Hyprland plugin** section after Shell holds the [title bars](@/docs/title-bars.md#installing)
plugin: its card, with a status line showing the progress or outcome of an install, an update or a
rebuild, and a wavy progress bar that fills with the finished `hyprpm` commands and the stages of `hyprpm update` while one runs. The section's header has an
**Install** button while `proscenio_hyprland` is not enabled in `hyprpm`, with the notice that says so
above the card, or an **Update** button once it is. The section switches between the two when a
session enables the plugin. **Appearance › Windows › Title bars** ends with a row that opens this page.

![The Packages subpage listing the pending packages with their old and new versions](/img/screenshots/settings-system-update-packages.webp)

**Packages** opens a page with every pending package, each with its installed and its new
version: under **Repositories** those the [check](@/docs/sidebar.md#updates) finds in the repositories,
under **AUR** those `paru -Qua` or `yay -Qua` reports, and under **Flatpak** the apps and runtimes
the [check](@/docs/sidebar.md#updates) finds, each with its new version, or its branch when it has no
version, and its remote, such as `stable · flathub`; **Flatpak** shows only while one is pending. A package's name can be selected, and the
copy button at the end of its row copies the name; the button shows a check for a moment. Left of
the copy button, an open-in-new button opens the package's web page in the default browser, and its
tooltip shows the address. A repository package links to the `%URL%` of its entry in the sync
database, an AUR package to `https://aur.archlinux.org/packages/<name>`. A package without an
`http` or `https` address has no such button; a Flatpak update has none.
**Commits** opens a page with every new commit: its subject and, below it, the first seven
characters of its hash, which can be selected; the copy button at the end of the row copies the
full hash. Each of
these pages has an **Update** button beside the title of its first list
(**Repositories**, or **AUR** when no repository package is pending, or **Flatpak** when neither is; **Commits**). It starts the same
update as the button on this page, with the same confirmation dialog. The **Packages** and
**Commits** rows are unavailable while their count is 0, so a check
that failed and found no package leaves **Packages** closed, with **Could not check for updates**
on the row. When part of the last check failed and some packages
were found, the Packages page reads **Could not check for updates** above them. A page that is open
when its last item goes reads **Up to date**. Updates run without a terminal, in a systemd scope
of their own so that restarting the shell does not stop them, and one at a time: every **Update**
button is disabled while one runs.

From the confirmation until the update or an installation of [optional features](#optional-features)
ends, the shell holds `systemd-inhibit --what=sleep --who=proscenio --why="Updating or installing" cat`,
so the computer does not go to sleep on its own; dimming, the automatic lock and turning the displays
off go on as usual. A request to sleep fails while the inhibitor is held, without a password prompt:
the session screen's **Sleep** sends the notification **Sleep is off until the update ends**, the lock
screen shows the same under the password field, and the idle timer's suspend says nothing. A critically
low battery still suspends the computer: the shell releases this inhibitor, the one of Keep awake and
the one for games first, and takes them again after resume or when the suspend fails. Closing the lid
also suspends the computer, as logind ignores inhibitors for the lid by default.
Without the inhibitor the update
runs all the same. A shell that restarts releases it, while the update goes on.

An update or an installation does not start while a filesystem it writes to has less than 5 GiB free
for an ordinary user: the ones holding `/` and `/var/cache/pacman/pkg`; for **Update** under Shell,
also the one holding `~/.cache/proscenio/package`; and when AUR packages are built, also the one
holding `~/.cache`. The confirmation dialog then names the directory, the free space and the space
needed, and has only **Cancel**; an installation of optional features reads the same under the list
of features. No password is asked for. When the free space cannot be read, the update goes ahead.

Each update asks for the password once, after its confirmation dialog, through polkit's action
`dev.fEst.Proscenio.packages`, in the shell's own dialog, by opening a root session of
`proscenio-packages`. Whatever the update
builds installs through that session: `paru`, `yay` and `makepkg` get
`/usr/lib/proscenio/proscenio-packages` as their `sudo` or `PACMAN_AUTH`, which passes their calls to
`pacman` on to the session over an abstract Unix socket, and only with the session's random token,
which the shell hands them in their environment. The session takes a call only from a process of the
user who opened it that descends from the `paru`, `yay` or build the shell started for this update,
and holds at most 8 unanswered connections. An install of package files goes through libalpm; any
other call runs `/usr/bin/pacman` in the session. The session ends with the update. When libalpm
refuses the transaction over conflicting files, missing dependencies, conflicting packages or a
wrong architecture, the log names the error and, below it, each cause in `pacman`'s words, such as
`<package>: <path> exists in filesystem` or `unable to satisfy dependency '<dependency>' required by
<package>`, at most 100 of them followed by `and N more`. Every failure the helper reports releases
the transaction and with it the database lock.

After each upgrade and each call passed on to it that succeeds, the session refreshes the
[login screen](@/docs/login-screen.md#setting-it-up) files, but only while `/etc/greetd/config.toml` runs a
command from `/usr/share/proscenio/greeter/`: `greetd.toml` and `tmpfiles.conf` there replace
`/etc/greetd/config.toml` and `/etc/tmpfiles.d/proscenio-greeter.conf` when they differ, each copied
into `/var/lib/proscenio/backup/<seconds since 1970>/` first, and a new `tmpfiles.conf` creates
its folders at once. The log says which file changed; the login screen uses it from the next boot.
Then, when the package's `/usr/lib/systemd/system/greetd.service.d/proscenio.conf` exists, an older
`/etc/systemd/system/greetd.service.d/proscenio.conf` is backed up and removed, and systemd reloads
its units.

The Flatpak commands run once the session has ended, only when the packages succeeded, as the user:
`--user` needs no authorization, and `--system` asks polkit through Flatpak's own system helper,
which the shell's [polkit agent](@/docs/polkit.md) answers. Their output follows the packages' in the log,
and the progress bar ends with them. A command that fails does not keep the other from running.
When only Flatpak updates are pending, no session opens and no `proscenio-packages` password is
asked for.

When a system update succeeds, the shell checks whether the [title bars](@/docs/title-bars.md) plugin was built
for the installed Hyprland and, when it was not, rebuilds it with `hyprpm update`, as
[Rebuilding after a Hyprland update](@/docs/title-bars.md#rebuilding-after-a-hyprland-update) describes.

**Update** under System refreshes before it installs anything, without a password.
`proscenio-packages plan` synchronizes the private copy of the package databases, the one the
[check](@/docs/sidebar.md#updates) keeps in `~/.cache/proscenio/pacman`, and plans the upgrade there as the
user, while `paru -Qua` or `yay -Qua` lists the AUR packages (see below). The counts and lists of
this page and of the [sidebar](@/docs/sidebar.md#updates) show the refreshed result, and a dialog shows
what the update would install, the same list the update installs. Under **Repositories** each
package of the transaction has its installed and its new version; a package that comes in as a
dependency has its new version alone, and a package the transaction removes reads **removed** in
place of a new version. Under **AUR** come the packages `paru -Qua` or `yay -Qua` lists, and under
**Flatpak** the updates `flatpak remote-ls --updates` lists, queried at the same time as the AUR
listing. The rows have the same copy and open-in-new buttons as the Packages page.
**Update N packages** asks for the password, unless only Flatpak updates are listed, and installs
the list; N counts the dependencies and removals as well, so it can be more than the count on the
**Packages** row. **Cancel**, Escape, a click outside the dialog and closing the Settings window end
the update before any password is asked for, and so does closing the window while the refresh runs.
When the refresh finds no package and no Flatpak update, no dialog opens and the
output below reads **Up to date**. When the AUR listing fails, the update stops there and the
output reads **Could not check for updates**; so it does when the plan fails, such as with no
network, and the log names the error. Either message stays until the next check or update.

Every request `proscenio-packages` sends to a mirror, in the check, the refresh and the root session,
and every request of the `pacman` the session runs, carries the User-Agent
`proscenio-packages/<version> (<system> <machine>) libalpm/<version>`, the form `pacman` uses,
unless `HTTP_USER_AGENT` is already set and not empty.

A package reads **Needs a reboot** beside its versions, and a line above the list counts those
packages, when it is installed and any of these holds:

- Its installed version ships a kernel image, `usr/lib/modules/<release>/vmlinuz`, or a kernel
  module, a `.ko` file with or without `.zst`, `.xz` or `.gz`, under `usr/lib/modules` outside a
  `build` folder. That covers the kernel packages and prebuilt drivers such as `nvidia-open`.
- Its installed version ships DKMS sources, `usr/src/<folder>/dkms.conf`.
- Its name ends in `-ucode`, the CPU microcode, or in `-dkms`.
- It is `systemd` or `glibc`.

The file list is the `files` entry of the installed version in `/var/lib/pacman/local`; the files of
the new version are not known before it downloads, and a package that comes in as a dependency has
no installed version.

A system update upgrades the packages it listed, no others, from the databases it listed them
from. `proscenio-packages plan` plans the same upgrade as `pacman -Syu` in the private copy of the
databases: the packages to upgrade, to install as dependencies and to remove. The shell sends that
list and the path of the copy to the root session, which downloads no database. The session copies
the `.db` and `.db.sig` files that the repositories of `pacman.conf` have in the copy's `sync`
folder into `proscenio-stage` inside the pacman database folder, which also links the system's
installed packages, with their times. It refuses the copy when:

- the path is not inside the home folder `/etc/passwd` gives the user who opened the session, or
  contains `..`;
- the home folder is not a folder or belongs to another user;
- a folder below the home folder on the way, or the `sync` folder, is not a folder, is a symbolic
  link, or belongs to another user;
- a database is a symbolic link, is not a regular file, or belongs to another user;
- a database file is larger than 256 MiB, the files together are larger than 512 MiB, or the folder
  holds more than 128 database files or none;
- a database the copy holds lacks the `.db.sig` file the system `sync` folder has for it, so a
  signed database cannot be replaced by an unsigned one.

Each file is copied from the file as opened, and must belong to the user, so a change made to the
copy afterwards does not reach the stage. `plan` checks the path and the folders on the way
the same way before the password is asked for. The session takes pacman's `db.lck`, which stops the
update when another package manager holds it, plans the upgrade in the staged copy and refuses to
go on when it differs from the list in any package or version, such as when the repositories or the
installed packages changed since the list was made, or when the copy was changed: nothing is
installed, the system databases stay as they are and the log names the packages that differ.
libalpm checks the signatures of the staged databases when it loads them, as the `SigLevel` of
`pacman.conf` requires; with the default `DatabaseOptional`, a repository whose system folder has
no signature file may also come without one. Otherwise the session moves the staged databases into
the system folder, releases `db.lck` and takes it again, plans once more against them and commits the
transaction if it still equals the list, without a synchronization. When the AUR listing fails, the
update stops before it installs anything. The AUR step installs the listed AUR packages by name, with
the version AUR has when it builds them. The staged copy is removed when the session ends and replaced
by the next update's.

Before it downloads, the session removes partial downloads that cannot complete. For each package of
the transaction that no `CacheDir` of `pacman.conf` holds yet, it removes `<file>.part` from every
cache folder when the file is at least as large as the package, or when it does not start the way a
`.zst`, `.xz` or `.gz` package starts, such as an error page a mirror sent; `<file>.sig.part` goes
with it. libalpm would take a file of the package's size as downloaded and stop with **could not
find or read package**, and would append to any other such file a download that cannot complete a
valid package. The log names each file removed. A `.part` that is a symbolic link, is not a regular file
or does not belong to root stays in place, and the log names it. When the commit fails because a
package file is missing or corrupted, the log names the error, and the session starts the transaction
once more, no more than once: it plans the upgrade again, checks it against the list, removes such
files again, downloads and commits. When a package file is still missing or corrupted, the error
names it.

**Update** under Shell also refreshes first, without a password: it asks the GitHub API for the
commits again, which updates the count and the list on this page and in the
[sidebar](@/docs/sidebar.md#updates). A dialog then lists the commits, each with its subject and the
first seven characters of its hash, under **Commits**, with **Cancel** and **Update**. **Cancel**,
Escape, a click outside the dialog and closing the Settings window stop before the password is asked
for. The shell builds `main` as it is when the build starts, so a commit that lands after the refresh
is installed as well. The output reads **Up to date** when the refresh finds no commit and **Could
not check for updates** when the request fails.

**Update** appears once an update has started. It reads **Checking for updates…** while the update
refreshes and the dialog is open, **Updating…** while the update runs, then **Done** or **Failed** by
its exit status. When a libalpm hook that runs after the packages are installed fails, such as the one
that rebuilds the initramfs with mkinitcpio, the output reads **Packages were installed, but something
failed afterward:** with the description of each failed hook and **Check the log before you restart the
computer.**, in place of **Done** or below **Failed**; the rest of the update runs as usual. A hook of a
transaction that `/usr/bin/pacman` runs in the session, such as an install of build dependencies, and a
package's own install script that fails show only in the log. During a system update a bar shows the
progress once the dialog is confirmed, with the step under it: checking, downloading by bytes,
installing package by package, running hooks, or building an AUR package. The repositories and AUR share
the bar, half each when both have packages; a source with nothing to install keeps a tenth for its
check. Within a source, the check takes a tenth, the work eight tenths and the hooks the last tenth.

**Log** opens the output under the bar. It scrolls along with the output unless scrolled up, opens
with the command that runs and ends with how long the update took and, when it failed, its exit
code. Of a line a progress meter redraws with carriage returns, only the last drawing is kept, and
terminal colors are dropped. The log lasts until the next update or
[installation](#optional-features), or until the shell restarts. When an update ends, the shell
checks again.

### Optional features

The page lists the features that need a program or service proscenio does not depend on, under
**Network**, **Power**, **Sound**, **Screenshots & Recording**, **Desktop** and **Apps**; the list is
`protocol/src/catalog.rs`. Each row says what the feature gives and, under it, its packages and
their state: **Installed** when each of them is installed or provided by an installed package, as
`pacman -T` tells; nothing more when the missing ones are in the repositories, as `pacman -Slq`
lists them; **AUR** when one is not; and **Needs paru or yay** when one is not and neither AUR
helper is installed. A row whose feature also needs the system set up says **Not set up** while its
packages are installed and the setup is not complete, and can be checked again to complete it.
Clicking anywhere on a row checks it. Installed rows show a checked box that
cannot be changed, rows that need an AUR helper cannot be checked, and no row can while an
installation runs. When `pacman` cannot tell, the section says **Could not check the packages** and
no row can be checked.

The keyring row offers `oo7` in place of GNOME Keyring. While `oo7` is not installed and
`org.freedesktop.secrets` is owned or activatable on the session bus, the row says **Another keyring
is installed** when GNOME Keyring's `/usr/lib/systemd/user/gnome-keyring-daemon.service` does not
exist, or when the name has an owner the shell cannot identify as `gnome-keyring-daemon`. It also
says so when the bus cannot be asked. Such a row cannot be checked, and the **Documentation** button beside it opens [Switching to oo7](@/docs/switching-to-oo7.md).
After the helper, the shell masks `gnome-keyring-daemon.service` and `gnome-keyring-daemon.socket`
for the user while GNOME Keyring stays installed, or unmasks them once it is gone, then runs
`systemctl --user enable oo7-daemon.service`, with `--now` when nothing serves
`org.freedesktop.secrets`, before the AUR packages of the same installation. When one of these
fails, the installation ends as **Failed** with the reason in the log.

**Install**, beside the title, installs the missing packages of the checked rows. Those in the
repositories go first, through `pkexec /usr/lib/proscenio/proscenio-packages install` and their
names, along with the installed packages of the rows that are **Not set up**. The helper takes only
package names of that list, skips those already installed, and installs the rest explicitly with their
dependencies from the package databases as they are, without refreshing them, running the libalpm
hooks as an update does. It refuses when a package is in `IgnorePkg` or `IgnoreGroup`. When an
installed package is older than the databases, or a download fails, as it does when the databases
are out of date, it exits with status 3, and the section says **The system may be out of date. Update it
first, then install again.** above an **Updates** row that opens [Updates](#updates). The AUR packages
follow through `paru -Sa` or `yay -Sa`, the way an update installs them, in a root session of
`proscenio-packages install-session`, which asks for authentication on its own.

The packages of rows that need the system set up always go through `install`. After installing, in
the same call, the helper sets up the features of those rows, whether their packages were installed
just now or before. Each system file it replaces is first copied to `/var/lib/proscenio/backup/`,
into a folder named after the seconds since 1970, and the new contents are written to a file beside
it and renamed over it.

| Row | Setup | Complete when |
|---|---|---|
| Brightness of external monitors | Creates the system group `i2c` if it is missing, adds the user to `video` and `i2c`, which applies from the next login, adds `i2c-dev` to `/etc/modules-load.d/i2c-dev.conf` and loads the module | the user is a member of both groups in `/etc/group` and that file lists `i2c-dev` |
| Unlocking the keyring with the session | Adds `pam_oo7.so` to the files in `/etc/pam.d` that use `pam_gnome_keyring.so`, as [Switching to oo7](@/docs/switching-to-oo7.md#unlocking-at-login) describes. Then it removes `gnome-keyring` when no other package requires it, no rule in `/etc/pam.d` or `/usr/lib/pam.d` uses `pam_gnome_keyring.so` other than as `optional`, every file that uses it names `pam_oo7.so`, in `/etc/pam.d` and in `/usr/lib/pam.d` where `/etc/pam.d` has no file of that name, and `oo7-daemon.service` is installed. Otherwise, the log says why it stays | `systemctl --user is-enabled` says `enabled` for `oo7-daemon.service` and, while `gnome-keyring-daemon.service` is installed, `masked` for both GNOME Keyring units, and, with oo7's PAM module installed, every file in `/etc/pam.d` that uses `pam_gnome_keyring.so` names `pam_oo7.so` |
| The proscenio login screen | Copies `greetd.toml` and `tmpfiles.conf` of the [login screen](@/docs/login-screen.md#setting-it-up) into `/etc`, removes an older `/etc/systemd/system/greetd.service.d/proscenio.conf`, creates the folders of the tmpfiles file, adds `pam_oo7.so` to `/etc/pam.d/greetd` as that page describes, disables the display manager `display-manager.service` names and enables `greetd.service`. When greetd cannot be enabled, the previous display manager is enabled again. After it, the shell turns off `lock.launchOnStartup` | `display-manager.service` names `greetd.service`, `/etc/greetd/config.toml` runs a command from `/usr/share/proscenio/greeter/`, `/etc/tmpfiles.d/proscenio-greeter.conf` exists, and, with oo7's PAM module installed, `/etc/pam.d/greetd` loads `pam_oo7.so` or `pam_gnome_keyring.so` |

While an installation runs and after it ends, the section shows **Installing…**, **Done** or **Failed**,
or the failed hooks as [Updates](#updates) does, with the progress bar, the step and the **Log** of
[Updates](#updates); the Updates page shows them too. When an installation or an update ends, the page
checks the packages again. The [welcome window](@/docs/first-run.md#the-welcome-window) holds the same
section.

### About

| Section | Shows |
|---|---|
| Device | the host name and kernel from `/proc/sys/kernel`, the first `model name` in `/proc/cpuinfo`, the graphics controllers `lspci -mm` lists, `MemTotal` from `/proc/meminfo` in GiB, and the session, `XDG_CURRENT_DESKTOP` with Wayland or X11. A row with no value is hidden |
| Storage | one card per `/dev/` device `df` lists, squashfs left out: the mount point, the share used, a bar, the free and total space, and the device and filesystem. Hidden without disks |
| Distro | the name, logo and home page from `/etc/os-release`, with buttons for its documentation, support, bug report and privacy policy pages |
| Shell | proscenio's logo, in the palette's primary fixed colors, with the repository link; the version, `r<commits>.<short hash>` of the build's git checkout, or the crate version outside one; the GTK version it runs on; the settings window's renderer, Cairo, OpenGL or Vulkan; and buttons for the documentation and the issues |

Links open in the default handler.

### Services

| Section | Control | Key | Default | Range |
|---|---|---|---|---|
| Resources | Polling interval (ms) | `resources.updateInterval` | 1000 | 100–10000, in steps of 100 |
| Conflict killer | Kill notification daemons without asking | `conflictKiller.autoKillNotificationDaemons` | off | |
| Updates | Enable update checks | `updates.enableCheck` | on | |
| Updates | Include Flatpak apps | `updates.includeFlatpak` | on | |
| Updates | Check interval (mins) | `updates.checkInterval` | 120 | 60–1440, in steps of 60 |
| Pending package thresholds | Advise updating at | `updates.adviseUpdateThreshold` | 1 | 1–1000, in steps of 25 |
| Pending package thresholds | Strongly advise updating at | `updates.stronglyAdviseUpdateThreshold` | 200 | 1–2000, in steps of 25 |
| Weather | Enable GPS based location | `bar.weather.enableGPS` | off | |
| Weather | Fahrenheit unit | `bar.weather.useUSCS` | off | |
| Weather | City name | `bar.weather.city` | | |
| Weather | Polling interval (m) | `bar.weather.fetchInterval` | 10 | 5–50, in steps of 5 |

**Conflict killer**: when the shell starts, it looks for a running `mako` or `dunst`, which conflict
with its own notification server. With the switch on it stops them (`pkill -x`); otherwise a dialog
asks, with **Always**, which also turns the switch on, **No** and **Yes**.

**Updates** counts the packages that can be upgraded and the commits the shell is behind; the
[sidebar](@/docs/sidebar.md#updates) describes how. The interval and both thresholds are disabled while
checks are off. From **Advise updating at** pending packages, the bar shows its updates indicator
and the sidebar its update buttons; from **Strongly advise updating at**, the indicator turns to the
error color. **Include Flatpak apps** counts the Flatpak updates with the packages; it, its
search result and everything else about Flatpak exist only while `flatpak` is installed.

The weather comes from wttr.in: for the position GeoClue gives while GPS based location is on, and
otherwise for the city named here.

### Advanced

| Section | Control | Key | Default | Range |
|---|---|---|---|---|
| Workarounds | Dead pixel workaround | `interactions.deadPixelWorkaround.enable` | off | |
| Rendering | Cairo, OpenGL or Vulkan | `renderer` | Cairo (`cairo`) | `cairo`, `opengl`, `vulkan` |

Hyprland leaves one pixel at the right and bottom edges out of interactions; the dead pixel
workaround is for screen corners that do not react to the pointer.

**Renderer** picks GTK's renderer for the whole shell. Cairo draws on the processor and holds no
graphics memory; OpenGL and Vulkan draw on the graphics card. A choice that differs from the
renderer in use shows a notice with a **Restart shell** button, and the restart reopens the settings
on this subpage.

A new renderer is on trial until it is kept. Picking it stores the renderer in use in
`rendererFallback`. After the restart, a dialog drawn with Cairo asks whether to keep it, counting
down 15 seconds: keeping clears `rendererFallback`, while reverting, closing the dialog or letting
the time run out restores the previous renderer and restarts the shell. The same answers are IPC
calls, `renderer keep` and `renderer revert`, and `proscenio ipc call renderer reset` returns to
Cairo from a terminal; see [IPC](@/docs/ipc.md). A `GSK_RENDERER` set in the environment wins over the
choice.

**Shell usage** shows the shell's own load every 2 seconds while the page is open: CPU (of one core)
and resident memory from `/proc/self`, and GPU and video memory from the DRM `fdinfo` of the shell's
own GPU clients, the busiest engine and the video or local memory, falling back to shared memory when
the video or local memory is zero, unreadable or missing; a region a client reports both as
`drm-total-` and as `drm-memory-` counts once, by its `drm-total-` size when that is readable. An
engine's load is its busy time over the elapsed time, or, on drivers that count cycles such as xe,
the busy cycles of each client over the GPU's cycles, added up per engine of each GPU; an engine
class with several instances is divided by the instance count the driver reports. When the shell
has no DRM client, or none of its clients' `fdinfo` has a readable engine time, busy and total cycle
counts or memory size, as on the proprietary NVIDIA driver, `nvidia-smi pmon` gives the shell's
rows: the busiest GPU's load and the video memory it reports on each GPU or GPU instance, added up.
A dash means the driver reports nothing.
