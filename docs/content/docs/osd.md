+++
title = "On-screen display"
description = "The small indicator that shows volume, brightness, gamma, keyboard brightness, the lock keys, the keyboard layout, the microphone, the audio output or the power profile for a moment when one of them changes, the focused app's volume on an IPC command, and the volume protection message under it."
+++

When the volume, the screen brightness, the gamma, the keyboard brightness, a lock key, the keyboard
layout, the microphone mute, the default output or the power profile changes, a small pill appears at
the bottom of the screen, above the dock, with an icon and a name, usually with a value, and goes away
after a second. It also shows the focused app's volume when you change it with
[an IPC command](@/docs/ipc.md). The source is `src/panels/osd.rs`.

![The volume indicator at 40 percent](/img/screenshots/osd.webp)

## What shows it

| Change | Indicator |
|---|---|
| The default output's volume or mute changes | Volume |
| You run `audio incrementFocused` or `audio decrementFocused` | App volume |
| A monitor's brightness changes | Brightness |
| The gamma changes | Gamma |
| The keyboard backlight's level changes, on a machine that has one | Keyboard brightness |
| Volume protection steps in | Volume, with the reason under it |
| Caps Lock or Num Lock is switched | Caps Lock or Num Lock |
| The keyboard switches to another layout | Keyboard layout |
| The default microphone is muted or unmuted | Microphone |
| The default output becomes another device | Audio output |
| power-profiles-daemon switches to another profile | Power profile |

Volume changes count only after the shell has read the output once, so starting the shell or
switching the default output does not show it. The same holds for the first layout, the first
profile and the first lock state the shell reads, and a layout without a name shows nothing.

| Indicator | Icon | Name | Value | Bar |
|---|---|---|---|---|
| Volume | `volume_off` when muted, else `volume_up` | Volume | the output volume | 0 to 100% |
| App volume | `volume_off` when all the app's streams are muted or it has none, else `volume_up` | the app's name from its desktop entry, else the stream's name, else the window class | the loudest stream's volume, empty without a stream | 0 to 100%, none without a stream |
| Brightness | `routine` while night light is on, else `light_mode` | Brightness | the focused monitor's brightness | 0 to 100% |
| Gamma | `wb_twilight` | Gamma | the gamma of the screen's color matrix | 25 to 100% |
| Keyboard brightness | `backlight_high` | Keyboard brightness | the keyboard backlight's level | 0 to 100% |
| Caps Lock | `shift_lock` when on, else `shift_lock_off` | Caps Lock | On or Off | none |
| Num Lock | `dialpad` | Num Lock | On or Off | none |
| Keyboard layout | `keyboard` | the layout's name, as the bar's layout button tooltip shows it | none | none |
| Microphone | `mic_off` when muted, else `mic` | Microphone | Muted, or the microphone volume while unmuted | 0 to 100% while unmuted |
| Audio output | `headphones` for a headphone, headset or hands-free form factor, `tv` for HDMI, `bluetooth_audio` for a Bluetooth device, else `speaker` | the device's description | none | none |
| Power profile | the icon of the [quick toggle](@/docs/quick-toggles.md) | Power Saver, Balanced or Performance | none | none |

Only a mute change shows the microphone. A volume change does not, since apps adjust the
microphone gain on their own all the time.

The brightness icon grows and turns as the level rises: from 20 pixels and upright at 0% to 30
pixels and upside down at 100%, easing over 400 ms.

**Brightness and gamma.** The `brightness` IPC functions `increment` and `decrement` and the
brightness scroll areas step the focused monitor's brightness by 5%. Stepping down past 0% dims the
screen further through its color matrix instead, in 5% steps of gamma down to 25%; stepping up brings
the gamma back to 100% first, then raises the brightness. That is when the gamma indicator shows.

**Lock keys.** Hyprland has no event for the lock state. A block in `binds.lua` binds `Caps_Lock`
and `Num_Lock`, non-consuming and on release, with any modifiers held (see
[Lock keys](@/docs/hyprland.md#lock-keys)). Each bind posts the custom event `proscenio-lock-key`, which
makes the shell read `j/devices`; it shows a lock only when
the main keyboard's `capsLock` or `numLock` differs from the last reading. A lock that the layout
does not produce as the keysym `Caps_Lock` or `Num_Lock`, for example Caps Lock remapped to Escape
by an XKB option, shows nothing.

**Microphone.** With `osd.microphone` on, the indicator replaces the notification that says the
microphone is muted or unmuted; with it off, the notification is sent as before. The alert sound
under `sounds.microphone` plays either way.

**Switches.** Each of the six new indicators has a switch, all on by default, in the settings app
under *On-screen display* (see [System settings](@/docs/settings-system.md)).

| Indicator | Key |
|---|---|
| Caps Lock | `osd.capsLock` |
| Num Lock | `osd.numLock` |
| Keyboard layout | `osd.keyboardLayout` |
| Microphone | `osd.microphone` |
| Audio output | `osd.audioOutput` |
| Power profile | `osd.powerProfile` |

## Where and for how long

There is one indicator at a time, on the focused monitor. It is centered horizontally, 5 px above the
top of the dock, the same distance the dock keeps from the edge of the screen. The position is the
same whether the dock is shown or hidden. With the dock disabled, the indicator sits 5 px above the
bottom edge of the screen. A horizontal bar at the bottom (`bar.bottom`) moves it up by the height
the bar reserves. If the focus moves to another monitor while it shows, it moves there.

It stays for `osd.timeout` milliseconds (default 1000), counted again from every change. The
setting is *Stays on screen for (ms)* on the **Notifications** page of the settings app, under
*On-screen display* (see [System settings](@/docs/settings-system.md)).

Each indicator has its own switch under **Indicators to hide** on the
[Games](@/docs/settings-apps.md#games) page, and an indicator whose switch is on does not show on a monitor
that has a [game on screen](@/docs/settings-apps.md#games); one that is showing there closes when the game
appears. The `osdVolume` shortcuts and IPC functions follow the switch of the indicator they would
show. The volume, brightness and the other values still change. Gamma follows the Brightness switch.

| Indicator | Key |
|---|---|
| Volume and app volume | `games.hideOsdIndicators.volume` |
| Brightness and gamma | `games.hideOsdIndicators.brightness` |
| Keyboard brightness | `games.hideOsdIndicators.keyboardBacklight` |
| Caps Lock | `games.hideOsdIndicators.capsLock` |
| Num Lock | `games.hideOsdIndicators.numLock` |
| Keyboard layout | `games.hideOsdIndicators.keyboardLayout` |
| Microphone | `games.hideOsdIndicators.microphone` |
| Audio output | `games.hideOsdIndicators.audioOutput` |
| Power profile | `games.hideOsdIndicators.powerProfile` |

A key that is not set takes the value of `games.hideOsd`, off by default.

It closes early when:

- the pointer touches it;
- the pointer leaves, or moves 20 pixels away from, the place where you scrolled to change the
  value: the bar's scroll areas and the [screen corners](@/docs/screen-corners.md) close the indicator they
  opened this way.

The window exists only while the indicator shows: it is built on the first change and destroyed
when it closes. Each opening therefore starts at the current value, and only changes while it is
open are animated.

## Volume protection

With volume protection on, a volume change that is too large is undone and the indicator shows why,
in a box in the error color under the pill:

- *Illegal increment* when the volume jumps up by more than `audio.protection.maxAllowedIncrease`
  percent at once; the volume goes back to where it was.
- *Exceeded max allowed* when it goes over `audio.protection.maxAllowed` percent; the volume is set
  to the previous volume or the limit, whichever is lower.

| Setting | Key | Default |
|---|---|---|
| Enable | `audio.protection.enable` | off |
| Max allowed increase | `audio.protection.maxAllowedIncrease` | 10 |
| Volume limit | `audio.protection.maxAllowed` | 99 |

These are on the **Sound** page, under *Earbang protection* (see [Sound settings](@/docs/settings-sound.md)).

## Shortcuts and IPC

| Global shortcut | IPC (`osdVolume`) | Action |
|---|---|---|
| `osdVolumeTrigger` | `trigger` | Show the indicator that changed last (volume after start-up) for the usual time. |
| `osdVolumeHide` | `hide` | Close it. |
| none | `toggle` | Close it if it shows; otherwise show it with no timeout. |

```bash
proscenio ipc call osdVolume trigger
```

See [Shortcuts](@/docs/shortcuts.md) and [IPC](@/docs/ipc.md).
