+++
title = "Calendar"
description = "The panel the bar's clock opens, with a month view that shows Evolution Data Server events, and a pomodoro timer and stopwatch."
+++

Clicking the clock on the [bar](@/docs/bar.md) opens a panel with a navigation rail on the left and two
pages: **Calendar** and **Timer**. The source is in `src/panels/calendar/`, with the timer in
`src/services/session/timer.rs` and the events in `src/services/session/agenda/`.

![The calendar panel under the bar's clock](/img/screenshots/calendar.webp)

## Opening and closing

- A left click on the bar's clock toggles the panel. With a horizontal bar it hangs from the top
  edge, one bar height down, centered on the clock; with a vertical bar it opens beside the bar,
  centered on the clock vertically.
- The global shortcut `calendarToggle` (see [Shortcuts](@/docs/shortcuts.md)) toggles it on the focused
  monitor, and so do the `calendar` functions `toggle`, `open` and `close` over
  [IPC](@/docs/ipc.md), for example `proscenio ipc call calendar toggle`. It opens at the same place as
  from the clock.
- Escape closes it, and so does a click anywhere outside it.

The page that was open last is remembered in `~/.local/state/proscenio/states.json` (under
`$XDG_STATE_HOME` when that is set), so the panel opens on it again, also after a restart. Switching
pages slides the old one out and the new one in, and resets the page switched to: the calendar
returns to the current month and the timer to its first tab.

## Keys

| Key | Page | Action |
|---|---|---|
| Ctrl+Page Up, Ctrl+Page Down | any | Previous or next page |
| Escape | any | Close the panel |
| Page Up, Page Down | Calendar | Previous or next month |
| Page Up, Page Down | Timer | *Pomodoro* or *Stopwatch* |
| Space or S | Timer | Start, pause or resume the timer on screen |
| R | Timer | Reset the timer on screen |
| L | Timer | Record a lap, while the stopwatch runs |

## Calendar {#calendar-1}

A month grid of six weeks, starting on Monday, with today filled in the primary color and the days
of the neighboring months dimmed. The header shows the month and year; the two chevrons, the mouse
wheel and Page Up / Page Down move a month at a time; on a touchpad, 90 px of scrolling moves one
month. When the grid is away from the current month,
the title starts with `•`, and clicking it jumps back to today's month.

### Events

The events come from [Evolution Data Server](@/docs/installing.md) (EDS). The panel lists every calendar
that is enabled and selected in EDS, with the color it has there; which ones are selected, and
which web calendars exist, is set on **System › Calendars** (see
[System settings](@/docs/settings-system.md#calendars)). Without EDS, or without a selected calendar, the
events section does not appear.

A day with events has up to three dots under its number, one for each distinct calendar color.
Clicking a day selects it, with a lighter fill than today's; the selection starts on today, and
the jump back to today's month resets it. Under the grid, the selected day's weekday and date head
a list of its events, scrollable and empty with *No events*. Scrolling over a list with more events
than fit scrolls the list alone; over a shorter one it changes the month. Each event is a card with a bar in
its calendar's color, the title, and a second line with *All day* or the start and end in the
`time.format` pattern, followed by the first line of the location. An event that crosses midnight
is on both days, cut at midnight, and on a day it covers completely it reads *All day*. All-day
events come first, then the others by start time.

An event that carries an `X-PROSCENIO-NOTE` property, or a `URL` of the form
`proscenio://note/<id>`, stands for a note of the [left sidebar](@/docs/sidebar-left.md#adding-a-note-to-the-calendar). Its card shows a
note icon at the end, and clicking the card opens the left sidebar of the same screen on that note.
When the note has been deleted, the card's second line reads *This note no longer exists* instead,
and nothing else happens.

An event with a link to a video meeting shows a **Join** button, with a camera symbol, at the end of
its card. The link is the first one found, in this order, in the `X-GOOGLE-CONFERENCE`, `URL`,
`LOCATION` and `DESCRIPTION` properties. A link in running text ends at whitespace, a quote, an
angle bracket or a backslash, loses trailing punctuation, and reads `&amp;` as `&`. Only these are
meetings:

| Service | Link |
|---|---|
| Google Meet | `meet.google.com/abc-defg-hij` and `meet.google.com/lookup/…` |
| Zoom | `zoom.us` or any `*.zoom.us`, under `/j/` or `/my/` |
| Microsoft Teams | `teams.microsoft.com/l/meetup-join…`, `teams.microsoft.com/meet/…` and `teams.live.com/meet/…` |
| Jitsi Meet | `meet.jit.si/<room>` |
| Webex | `webex.com` or any `*.webex.com`, under `/meet/`, `/join/` or `/wbxmjs/`, or a `/j.php` link |

A link with a username in front of the host does not count. Clicking **Join** opens the link with
the default handler of the system, as `xdg-open` would. A card for a note has no **Join** button.

The panel asks EDS for the six weeks of the grid each time the month changes. EDS is started
through D-Bus activation when the panel opens and released when it closes, and the calendar list is
read again on each opening. While the panel is open, changes to the events, to the selected
calendars and to the calendar list show up within a moment.

Recurring events are expanded by the panel: `FREQ` of `DAILY`, `WEEKLY`, `MONTHLY` or `YEARLY`
with `INTERVAL`, `COUNT`, `UNTIL`, `WKST`, `BYDAY` (with ordinals such as `2TU` or `-1FR` for
monthly and yearly rules), `BYMONTHDAY` and `BYMONTH`, together with `EXDATE`, single-value `RDATE`
and instances moved with `RECURRENCE-ID`. The start date is always the first event of a series and
counts toward `COUNT`, also when the rule would not land on it; `EXDATE` removes `RDATE` dates too.
A rule with anything else (`HOURLY` or finer, `BYSETPOS`, `BYWEEKNO`, `BYYEARDAY`, `BYHOUR`,
`BYMINUTE`, `BYSECOND`, or a yearly `BYDAY` without `BYMONTH`) shows only its first event. Times in
a time zone the system does not know, such as a Windows zone name, count as local time. Cancelled
events and cancelled instances of a series are left out.

With **Calendar events** off (`time.calendarEvents`, on by default), under **Clock & Calendar** on
**System › Date & Time** (see [System settings](@/docs/settings-system.md)), the panel never contacts EDS.

## Timer

Two timers under a tab bar, **Pomodoro** and **Stopwatch**; drag sideways to move between them.
Both keep running with the panel closed.

### Pomodoro

A ring shows the time left in the current phase, with the time as `MM:SS`, the phase (*Focus*,
*Break* or *Long break*) and, in a badge, the number of the cycle. Under it are **Start** (which
reads **Pause** while running and **Resume** after a pause) and **Reset**, which goes back to the
first focus phase.

Focus and break alternate, and each return to focus starts the next cycle. The break of the last
cycle, the fourth with the defaults, is a long break, and the count then starts over at 1.

When a phase ends, a *Pomodoro* notification names the next phase and its length. With the
pomodoro sound on, the shell also plays `alarm-clock-elapsed` from the sound theme `sounds.theme`,
found under `/usr/share/sounds/<theme>/stereo/` and played with `paplay`.

| Setting | Key | Default |
|---|---|---|
| Focus | `time.pomodoro.focus` | 1500 seconds |
| Break | `time.pomodoro.breakTime` | 300 seconds |
| Long break | `time.pomodoro.longBreak` | 900 seconds |
| Cycles before long break | `time.pomodoro.cyclesBeforeLongBreak` | 4 |
| Pomodoro sound | `sounds.pomodoro` | off |

The durations are on **System › Date & Time**, under *Pomodoro*, where they are entered in minutes
(see [System settings](@/docs/settings-system.md)); the sound switch is on the **Sound** page (see
[Sound settings](@/docs/settings-sound.md)). The config file holds seconds, and a length outside its
range is held to it: focus 60 to 10800 seconds, break 60 to 3600, long break 60 to 7200. Fewer than
one cycle counts as one.

### Stopwatch

The elapsed time as `MM:SS`, followed by hundredths in a lighter color. The buttons are **Start**
(**Pause**, **Resume**) and a second one that records a **Lap** while running and reads **Reset**
when stopped. Once there is a lap, the time moves to the top and the laps list fills the space
under it, newest first. Each lap shows its number, the total time and, in the primary color, the
time since the previous lap.

### What survives a restart

The timer state is kept in `states.json` under `timer.pomodoro` and `timer.stopwatch`, with start
times taken from the wall clock. A running pomodoro or stopwatch carries on across a restart of the
shell and counts the time in between. A stopwatch that was not running starts again from zero, and
its laps are cleared.
