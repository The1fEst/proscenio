+++
title = "Notifications"
description = "proscenio as the session's notification server — what it accepts and keeps, where it saves them, the popups and their timeouts, the unread count, Do Not Disturb, sounds, per-app rules, and the cards notifications are shown on."
+++

proscenio is the session's notification server. A notification pops up in the top-right corner of
the screen, stays in the [sidebar](@/docs/sidebar.md)'s list until it is dismissed, and is saved to disk,
so the list survives a restart.

## The server

proscenio owns `org.freedesktop.Notifications` on the session bus and serves the Desktop
Notifications interface, version 1.2, at `/org/freedesktop/Notifications`:

| Member | Does |
|---|---|
| `Notify` | adds a notification, or replaces the one whose ID is given as `replaces_id` |
| `CloseNotification` | removes a notification, as its sender asks |
| `GetCapabilities` | returns `actions`, `body`, `body-hyperlinks`, `body-images`, `body-markup`, `icon-static`, `inline-reply` and `persistence` |
| `GetServerInformation` | returns `proscenio`, `fEst`, `0.1` and `1.2` |
| `NotificationClosed` | signals a removal, with reason 1 when it expired, 2 when the user dismissed it, 3 when `CloseNotification` closed it, 4 when the history limit removed it; a notification dropped on arrival, as a transient one without a popup or one over the flood limit, is signaled with reason 1 right after the reply to `Notify` |
| `ActionInvoked` | signals that the user clicked one of the notification's actions |
| `NotificationReplied` | signals the text the user sent from the notification's reply field |

The name is requested without taking it from its owner: while another notification daemon holds it,
proscenio waits in the bus queue and takes over when that daemon exits.

{% <admonition kind="note"> %}

Of the body markup, the cards show bold, italic, underline, strikethrough, links and images. A link
keeps only its `href`, shows in the primary color and opens in the default handler for its address;
a link without an `href` appears as its text. An `<img>` reads as its `alt` text in the line, and an
expanded card shows the image itself under the body, scaled down to fit 300 × 200 px, when its `src`
is a local file, given as an absolute path or a `file:` URI on this machine (no host, `localhost` or
its own host name); images from anywhere else are not
fetched. A notification's own picture comes through the `image-data` or `image-path` hint instead,
in the icon.

{% </admonition> %}

## What a notification carries

| Field | Comes from |
|---|---|
| ID | proscenio counts up from the Unix time in seconds at its start, or from the highest ID in the saved list when that is higher; a notification sent with the `replaces_id` of one still in the list keeps that ID and moves to the top, and one whose `replaces_id` names no notification in the list gets a new ID. One that replaces a notification of a list still locked in the keyring gets a new ID too, and the old one is removed once the list is read |
| app name | `app_name`; it also groups the notifications and keys the per-app rules |
| app icon | `app_icon`; an absolute path or `file:` URI in it is kept only by the file rule of the image row below, and otherwise counts as no icon; when that is empty, the icon of the desktop file named by the `desktop-entry` hint, else of a desktop file matching the app name by file name, `StartupWMClass` or `Name` |
| summary and body | as sent, with surrounding whitespace trimmed |
| image | the first valid pixels of the `image-data` and `image_data` hints, saved as a PNG; otherwise the first `image-path` or `image_path` hint that is an icon name (with no slash, colon, whitespace or leading `~`) or names an existing regular file with a UTF-8 path by an absolute path or a local `file:` URI; otherwise, when there is no app icon, valid pixels in the `icon_data` hint; with none of these, the card shows the app icon |
| actions | the identifier and label pairs from `actions`, except `inline-reply` |
| reply | the `inline-reply` action, if sent, with the `x-kde-reply-placeholder-text` hint |
| urgency | the app's urgency choice under [Per-app rules](#per-app-rules) when it has one, else the `urgency` hint: 0 low, 1 normal (the default), 2 critical |
| transient | the `transient` hint |
| timeout | `expire_timeout` |
| time | the moment it arrived |

## Duplicates and floods

`Notify` answers every call with an ID, but a call can be dropped before it adds anything:

| Dropped when | The call is answered with |
|---|---|
| `replaces_id` is 0 and a notification still in the list, from the same app with the same summary, body and urgency, arrived less than 5 s ago | the ID of that notification |
| the app already had 20 notifications accepted in the last second, unless this one is critical or its `replaces_id` names a notification in the list | a new ID that names nothing |

A call with a `replaces_id` is an update and never a duplicate. An update of a notification in the
list is not limited by the flood rule and does not count toward the 20, so the last update of a
progress notification always arrives. A dropped call changes nothing: no popup, no unread count, no
saved entry. Critical notifications are checked for duplicates but never limited by the flood rule.
Dropped calls do not count toward the 20.

## Storage

The list is saved to `~/.cache/proscenio/notifications.json.enc` (`$XDG_CACHE_HOME/proscenio/` when
that variable is set), encrypted with a key in your keyring, and rewritten on every arrival and
every removal. While the keyring is locked, the list is kept in memory and nothing is written; once
it is unlocked, the saved notifications return under the new ones. Without a keyring service the
file is the plain `notifications.json`; see [Encryption](@/docs/files.md#encryption). The list holds at
most 50 notifications, which is also the most the sidebar's list shows. When a 51st arrives, or a
longer list is read at startup, the oldest non-critical notification is removed, with reason 4, and
the oldest critical one only when every other is critical. The newest notification is never the one
removed. Decrypted, the file is a JSON array:

```json
[
  {
    "actions": [{ "identifier": "default", "text": "Open" }],
    "appIcon": "org.gnome.Nautilus",
    "appName": "Files",
    "body": "3 files copied",
    "image": "",
    "notificationId": 12,
    "summary": "Copy finished",
    "time": 1791158400000,
    "urgency": "1"
  }
]
```

`time` is in milliseconds since the Unix epoch, and `urgency` is the number as a string. The image
of a notification that sent raw pixels is `cache/notifications/<id>-<n>.png`, where `<n>` numbers
the image request; the file is `~/.cache/proscenio/notifications/<id>-<n>.png.enc`, encrypted like
the list. Until the image is ready, the card shows the app icon, or the image of the notification it
replaces. The file is deleted with its notification or when a replacement brings another image or
none; an image that is ready after a newer one is not shown.

When the shell starts and the keyring is unlocked, it reads the list back. Restored notifications do
not pop up and have no action buttons. Every saved image is checked against the `image-path` rule
above again, and a saved app icon that is an absolute path or `file:` URI is dropped unless it still
names an existing regular file on this machine; a notification left without an app icon gets the
lookup of a desktop file matching its app name again.

## Popups

![Three notification popups stacked in the top-right corner](/img/screenshots/notifications-popups.webp)

Each monitor has a popup surface on the overlay layer, namespace `proscenio:notificationPopup`,
anchored to the top-right corner, 410 px wide and as tall as its cards. Only one monitor shows
popups: Hyprland's focused monitor, following the focus as it moves. With
`notifications.forceMonitor.enable` on, it is the monitor named by `notifications.forceMonitor.name`
instead, as long as that monitor is connected.

Popups are hidden while the screen is locked. They are grouped by app like the sidebar's list, and
hold only the notifications that are still popping up.

A notification does not pop up while a sidebar is open, while Do Not Disturb is on (a critical
notification pops up anyway), while the screen is shared with `notifications.hideWhileSharing` on,
while the monitor that shows popups has a [game on screen](@/docs/settings-apps.md#games) with
`games.hideNotifications` on (a critical notification pops up anyway), or when its app has popups
turned off. It still goes to the sidebar's list, unless it is transient: then it is dropped, and
`NotificationClosed` signals reason 1 for its ID, which for a notification that replaces another is
the replaced one's.

The screen counts as shared while the screen-sharing state of the [bar's privacy
indicator](@/docs/bar.md#privacy-indicator) is on: an app capturing the screen through the desktop portal,
as meeting apps, browsers and OBS do, or a recorder such as `wf-recorder`, the shell's own
recordings included. The shell's own dock and overview previews and one-frame screenshots do not
count. When sharing starts, every popup ends at once, as when a sidebar opens.

With `games.hideNotifications` on, a notification that arrives while a game is on screen on the
monitor that shows popups never pops up, unless it is critical. It plays no sound and is not shown
later. It counts as unread and sits in the sidebar's list like any other, and a transient one is
dropped. When a game appears on that monitor, or the focus moves to a monitor that has one, the open
popups end at once, except critical ones.

```toml
[notifications]
silent = false        # Do Not Disturb
hideWhileSharing = true
timeout = 7000        # ms, for senders that ask for no time of their own
quietApps = []        # apps that never pop up
forgottenApps = []    # apps whose notifications are dropped once their popup ends
silentApps = []       # apps whose notifications play no sound
appUrgency = {}       # app name = "low", "normal" or "critical", replacing the urgency hint

[notifications.forceMonitor]
enable = false
name = "DP-1"

[sounds]
notifications = false # play a sound when a notification pops up
```

These are on the **Notifications** page of the [settings window](@/docs/settings.md): **Do not disturb**,
**Hide popups while sharing the screen**, **Stays on screen for (ms)** (1000 to 60000), **Always on one display** with its monitor list, and the
**Applications** subpage with a set of switches per app.

### Timeouts

| `expire_timeout` | The popup stays |
|---|---|
| `-1`, the usual value, or anything below 0 | `notifications.timeout` ms, 7000 by default |
| above 0 | that many ms |
| 0 | until it is dismissed or a sidebar opens |

`notifications.timeout` is clamped to the range of its setting; at 0 or below it acts as an
`expire_timeout` of 0. A critical notification (urgency 2) with an `expire_timeout` of 0 or below
acts as one of 0: its popup stays until it is dismissed or a sidebar opens, whatever
`notifications.timeout` says.

When the time runs out, a notification leaves the screen and stays in the sidebar's list; a
transient one is removed, with reason 1. Hovering a popup card pauses the timers of every
notification in it, and leaving the card restarts each timer with its whole timeout.

Opening a sidebar ends every popup at once, and removes the transient ones.

## The unread count

Every notification that pops up adds one to the unread count, unless it is transient, and so does
one held back only because the screen is shared. A notification that cannot pop up for another
reason never counts. A notification that replaces one already counted as unread does not count
again. An unread notification that is dismissed, answered, closed by its app or cleared leaves the
count. Opening a sidebar sets the count back to zero.

The [bar](@/docs/bar.md) shows a bell while there are unread notifications or Do Not Disturb is on. Unread
notifications put a dot on the bell, or their number with
`bar.indicators.notifications.showUnreadCount` on: **Unread indicator: show count** under
**Appearance › Bar**, see [Appearance settings](@/docs/settings-appearance.md). With Do Not Disturb on, the
bell is paused and carries no badge.

## Do Not Disturb

Do Not Disturb is `notifications.silent`. It can be switched in three places: the **Do not disturb**
switch in the settings window, the `notifications_paused` button under the sidebar's notification
list, and the Notifications [quick toggle](@/docs/quick-toggles.md). While it is on, notifications still
arrive and are kept, but they do not pop up and do not count as unread. A transient notification that
arrives then is dropped at once. A critical notification is the exception: it pops up and counts as
unread as usual.

Do Not Disturb can also end by itself. A right-click on the Notifications quick toggle opens a
dialog with these choices:

| Choice | Ends |
|---|---|
| For 15 minutes, 30 minutes, 1 hour, 3 hours, 8 hours | that long after the click |
| Until 8:00 | at the next 8:00, which is today's before 8:00 and tomorrow's from then on; the label writes the time in the `time.format` clock format |
| Until I turn it off | never; the same as the switch |

While a timed Do Not Disturb runs, the quick toggle's status reads *Until HH:MM* in the `time.format`
clock format instead of *Silent*. Switching Do Not Disturb off or on in any of the three places
above clears the end. `notifications.silent` stays the flag; the end is kept in
`~/.local/state/proscenio/states.json` under `notifications.silentUntil`, as seconds since the Unix
epoch. A shell that starts before the end carries on until it; one that starts after the end finds
Do Not Disturb off and sets `notifications.silent` to `false`. One timer is armed for the end and is
checked again after the computer resumes from sleep. The [IPC](@/docs/ipc.md) functions of the
`notifications` target set it from a script.

## Sounds

A notification that pops up plays a sound when `sounds.notifications` is on, which it is not by
default: the **Notifications** switch under **Alert Sound** on the
[Sound settings](@/docs/settings-sound.md) page. The sender can shape the sound with these hints:

| Hint | Does |
|---|---|
| `suppress-sound` | when `true`, the notification plays no sound |
| `sound-file` | an absolute path or a local `file:` URI of an existing file, played instead of the default sound; a path that is not an existing file counts as absent |
| `sound-name` | a name in the sound theme, played instead of the default sound when there is no usable `sound-file`; a name the theme does not have plays nothing |

While `sounds.notifications` is off, no notification plays a sound, whatever its hints say. With
neither hint, the sound is `message-new-instant`, or `dialog-warning` for a critical notification,
falling back to `message-new-instant` when the theme has no `dialog-warning`.

Names are looked up in the theme `sounds.theme` (`freedesktop` by default), then in the themes its
`index.theme` lists under `Inherits`, then in `freedesktop`, in `sounds` under `$XDG_DATA_HOME` and
every directory of `$XDG_DATA_DIRS`. Inside a theme, the folders of its `Directories` key are
searched, `stereo` when there is none, for `<name>.oga`, `.ogg` or `.wav`. A `<name>.disabled` file
silences the name. A name no theme has is shortened at its last dash and looked up again, so
`message-new-instant` finds `message` as a last resort.

The file is played with `paplay`, and at most one sound plays per second: a notification that
arrives within a second of the last sound plays none.

No sound plays for a notification that does not pop up (Do Not Disturb, an app with **Pop up** off,
an open sidebar, a shared screen), from an app with **Sound** off, for an update that replaces a notification in the list, or for a
call [dropped as a duplicate or flood](#duplicates-and-floods).

## Per-app rules

The Notifications page lists every app that has ever sent a notification, by app name; the names are
kept in `~/.local/state/proscenio/notification-apps.json.enc`, [encrypted](@/docs/files.md#encryption). Each app has three switches
and an urgency choice:

| Switch | Turned off |
|---|---|
| **Pop up** | the app goes in `notifications.quietApps`: its notifications go to the sidebar's list only |
| **Keep** | the app goes in `notifications.forgottenApps`: its notifications are treated as transient, so they are removed when their popup ends, never count as unread, and are dropped at once when they cannot pop up |
| **Sound** | the app goes in `notifications.silentApps`: its notifications play no sound, whatever their hints say |

The urgency choice is **Default urgency**, **Low urgency**, **Normal urgency** or **Critical
urgency**. A choice other than the default is stored in `notifications.appUrgency`, a table from app
name to `low`, `normal` or `critical`, and replaces the `urgency` hint of every notification the app
sends. It applies when the notification arrives, before anything else is decided: the notification
is saved with the chosen urgency, which also counts in the [duplicate](#duplicates-and-floods) and
flood checks (a critical one is never limited by the flood rule), the popup
[timeout](#timeouts), Do Not Disturb and the sound.

## Grouping

Notifications are grouped by app name. A group's time is that of its newest notification, and the
newest group comes first. Inside a group the newest notification comes first. The group's icon is
the app icon of the first notification that has one.

## The cards

The popups and the sidebar's list show the same cards, one per app. A popup card has a shadow and a
background color of its own.

![The sidebar with its quick toggles above a list of three notification cards](/img/screenshots/notifications-sidebar.webp)

### A collapsed card

A card starts collapsed and is at most 80 px tall, or 117 px when its newest notification takes a
reply. Its top line holds the summary when the group has one notification, or the app name when it
has several; how long ago the newest arrived; and the expand button, which shows the count when
there are several. Under it are the two newest notifications, one line each: the summary, then the
body. A group of one shows only the body there, since its summary is on the top line. The second
line is faded when the group has more than two. The newest notification's reply field, if it takes
one, sits under its line.

### An expanded card

An expanded card lists all its notifications, each with its body wrapped in full, the images of the
body under it, a row of buttons, and its reply field if it takes one. The buttons are `close`, the
sender's own actions, and `content_copy`, which copies the body text and turns into `inventory` for
1.5 s. With several notifications, each sits on its own background, tinted for a critical one.

### Replying

A notification sent with an `inline-reply` action has a reply field with a `send` button, shown
without expanding the card. Its placeholder is the `x-kde-reply-placeholder-text` hint, else the
action's label, else **Reply**. Enter or `send` signals `NotificationReplied` with the text, unless
it is blank, and removes the notification with reason 2. Escape empties the field; in an empty field
it does what it does elsewhere, such as closing the sidebar.

A notification whose reply field has the focus or holds unsent text stays at the top of its group,
whatever else the app sends or replaces, and the field keeps its text, cursor and focus. The group
returns to its usual order once the reply is sent, or the field is empty and loses the focus. A
notification that is closed takes its field with it.

A popup never takes the keyboard by itself, not even under the pointer: a click in a reply field
gives it the keyboard, and it gives the keyboard back when the pointer leaves the popups, Escape
empties the field, or the field goes. While a field holds text, its notification's popup timer
stops, and hovering no longer restarts it. The text is kept while the notification exists.

### The icon

The icon is a 38 px circle in the secondary container color. When the group holds a critical
notification, it is instead a burst shape, picked at random, in the primary container color. Inside
it, the first of these that applies:

1. for a group of one notification with an image, the image, cropped round, with the app icon, if
   any, as a small badge at the bottom right;
2. an app icon given as a file path, filling the circle;
3. an app icon given as an icon name;
4. a Material symbol guessed from the summary: `power` for "battery" or "power", `screen_record` for
   "record", `screenshot_monitor` for "screenshot", `update` for "update", `queue_music` for
   "music", `folder_copy` for a summary that starts with "file", and a few more; otherwise `chat`,
   or `priority_high` for a critical notification.

### Text

How long ago a notification arrived reads `Now` within the first minute, `5m` or `3h` the same day,
`Yesterday`, and the month and day before that.

A notification from a Chromium-based browser (Brave, Chrome, Chromium, Vivaldi, Opera, Microsoft
Edge) whose body starts with a link to the sending site loses that first paragraph.

### Input

| Input | Does |
|---|---|
| Click the expand button, or right-click the card | expands or collapses the card |
| Click the card | invokes the notification's `default` action, as its action button does; on an expanded card, the notification under the pointer, otherwise the newest of the group; nothing without a `default` action |
| Middle-click the card | dismisses the whole group |
| Drag a collapsed card sideways past 70 px | dismisses the whole group |
| Drag one notification of an expanded card sideways past 70 px | dismisses that notification |
| `close` | dismisses that notification |
| An action button | sends `ActionInvoked` to the sender, then removes the notification |
| Click a reply field, on a popup | gives the popups the keyboard until the pointer leaves them |
| A link in the body | opens it in the default handler |
| `content_copy` | copies the body text |
| Hover, on a popup | pauses the group's timers |

A drag starts only once the pointer has moved past GTK's drag threshold, so a press on a button stays
a click, and a swipe never counts as a click on the card. The cards next to the dragged one follow it part of the way, and letting go short of 70 px
springs them all back. A dismissed card slides out before it is removed. Dismissing a notification
signals `NotificationClosed` with reason 2 and deletes its saved image.

The `delete_sweep` button under the sidebar's list dismisses every notification.

## Notifications from the shell

proscenio sends its own notifications, such as low battery, the Pomodoro timer, screen recordings,
the microphone when `osd.microphone` is off, the weather and the wallpaper switcher, with the same
`Notify` call on the session bus, so they reach whichever server owns the name.

It also reports USB devices. When a removable USB device is plugged in or pulled out, it sends
"USB Device Detected" or "USB Device Removed" naming the vendor and model, read from sysfs or the
udev hardware database. These are low-urgency notifications from the app `Shell`; each one replaces
the last, and each plays the sound theme's `device-added` or `device-removed` sound while
`sounds.devices` is on, the default.
