+++
title = "Bluetooth and devices"
description = "The Bluetooth page, which pairs and connects devices through BlueZ, and the Devices page, which turns individual input devices on or off in Hyprland."
+++

Two pages of the [settings window](@/docs/settings.md) look after hardware: **Bluetooth** pairs and connects
wireless devices, and **Devices** chooses which input devices Hyprland listens to.

## Bluetooth

![The Bluetooth page with a connected, a paired and a new device](/img/screenshots/settings-bluetooth.webp)

The Bluetooth page talks to BlueZ (`org.bluez`) on the system bus. When BlueZ is neither running nor
ready to start on demand, the page is only a notice; it comes with the bluez package and runs as
`bluetooth.service`.

| Control | Does |
|---|---|
| Bluetooth | powers the adapter on or off (its `Powered` property) |
| Headset media buttons | lets the buttons of a Bluetooth headset control the active player (`bluetooth.mediaButtons`, default on; see [Headset media buttons](#headset-media-buttons)) |

While the headset buttons are on and the user unit `mpris-proxy.service` is active, a warning under
the switch says that it registers duplicate Bluetooth players and gives the command that turns it
off, `systemctl --user disable --now mpris-proxy.service`. The page checks the unit when it opens
and whenever the switch changes.

Without an adapter the page says "No Bluetooth Found", and with it powered off, "Bluetooth Turned
Off".

While the adapter is on, **Devices** lists what BlueZ knows: connected devices first, then paired
ones, then the rest, each group by name, with devices that have only an address last. A spinner beside
the title shows while discovery runs. The page keeps discovery going while it is open and nothing is
being set up, starting it again within a second whenever it stops, and ends it on leaving.

A device card shows its name, or its address, over its state: "Pairing…", "Connecting…",
"Connected", "Paired", "Not set up", or "Could not connect. Wake the device and try again" after a
failed connection. Its buttons:

| Button | Shown | Does |
|---|---|---|
| Pair | not paired | pairs, trusts and connects the device |
| Connect | paired, not connected | connects |
| Disconnect | connected | disconnects |
| Forget | paired | removes the device from the adapter (`RemoveDevice`) |

Pair, Connect and Disconnect are inactive while that device is pairing or connecting.

**Pairing** stops discovery, calls the device's `Pair` (giving up after 90 seconds), marks the
device trusted, waits 5 seconds for the bonding link to drop, and then tries to connect up to four
times, 1.5 seconds apart. **Connecting** stops discovery too and gives up after 15 seconds.

### Headset media buttons

For the whole session the shell also offers BlueZ a media player, so the buttons of a Bluetooth
headset or car kit (AVRCP) act on the [active player](@/docs/media-controls.md#the-active-player). The
player is `org.mpris.MediaPlayer2.Player` at `/dev/fEst/Proscenio/BluezPlayer` on the system bus.
The shell registers it with `org.bluez.Media1.RegisterPlayer` on every adapter that has `Media1`,
on an adapter that appears later, and again whenever BlueZ restarts. Turning the buttons off
unregisters it (`UnregisterPlayer`), and an adapter that goes away takes the player with it. A
registration that fails is tried again 30 seconds later, then after twice as long each time up to
30 minutes, and `org.bluez.Error.AlreadyExists` counts as registered. It answers only calls from
the owner of `org.bluez`, and anyone else gets `org.freedesktop.DBus.Error.AccessDenied`.

| Method BlueZ calls | Active player |
|---|---|
| `Play`, `Pause`, `Stop` | the same method |
| `PlayPause` | play or pause, as `mpris playPause` over [IPC](@/docs/ipc.md) |
| `Next` | next track, or the end of the track for a player that can only seek, as `mpris next` |
| `Previous` | previous track |

One of these methods that the active player does not allow, and any of them while there is no
player, gets `org.freedesktop.DBus.Error.NotSupported`.

The headset or car display sees the active player: its `PlaybackStatus` (`Stopped` without a
player), a `Metadata` with the title, first artist, album and length, the buttons it allows
(`CanControl`, `CanPlay`, `CanPause`, `CanGoNext`, `CanGoPrevious`), its `Position`, and the
shell's name as `Identity`. A track with no title, artist, album or length has the track id
`/org/mpris/MediaPlayer2/TrackList/NoTrack` and the position 0. Changes go to BlueZ alone as
`PropertiesChanged`, each with the current `Position` last; a change of `Position` alone, such as a
seek, is not sent.

`bluetooth.mediaButtons` (default `true`) turns the buttons off: with `false` the player shows
`Stopped`, and the shell unregisters it from every adapter.

### Pairing requests

For the whole session the shell is BlueZ's default pairing agent (`org.bluez.Agent1` at
`/dev/fEst/Proscenio/BluezAgent`, capability `KeyboardDisplay`), registered again whenever BlueZ
restarts. When BlueZ does not accept the agent, the Bluetooth page and the sidebar's Bluetooth dialog
say that pairing with a PIN may not work, with BlueZ's error, and the shell registers again when an
adapter appears. It answers only calls from the owner of `org.bluez`. Each request opens a dialog on the
focused monitor, titled "Pair with" the device's name, or its address while BlueZ has not listed it:

| Request | Dialog | Answers |
|---|---|---|
| PIN code | a field for 1 to 16 letters or digits | OK sends the PIN; Cancel cancels |
| Passkey | a field for up to six digits, spaces ignored | OK sends the passkey; Cancel cancels |
| Show a PIN code or passkey | the code to type on the device, passkeys as six digits; it takes the keyboard only when clicked | Close hides it, and BlueZ repeating the same code does not reopen it; it also closes once the device is paired, when BlueZ cancels, or after 90 seconds |
| Confirm a passkey | the six-digit passkey both sides show | Pair accepts; Cancel rejects |
| Allow pairing | a question | Allow accepts; Deny rejects |
| Allow a service | "Allow" the device "to connect?" with the service UUID | Allow accepts; Deny rejects |

Escape and a click outside the dialog act as Cancel or Deny. A rejection answers
`org.bluez.Error.Rejected` and a cancel `org.bluez.Error.Canceled`. A new request replaces an
unanswered one, which is canceled.

The sidebar's Bluetooth dialog lists the same devices; its **Details** button opens this page
([Sidebar](@/docs/sidebar.md)).

## Devices

![The Devices page listing the input devices, each with a switch](/img/screenshots/settings-devices.webp)

The Devices page turns individual input devices on or off. A mouse or keyboard often shows up as
several devices; turning off an extra one keeps it from taking over the keyboard layout. The
consumer control and system control devices are the ones that carry the media and power keys.

**Input devices** has one group per piece of hardware and a switch per device in Hyprland's
`devices` list (keyboards, mice, tablets, touch devices and switches), each with its kind's icon and
Hyprland's name for it. The main keyboard's row adds "main keyboard" and its active layout.

Devices are grouped by matching Hyprland's names to `/proc/bus/input/devices`. Devices whose
physical path is the same up to `/inputN` are one piece of hardware; devices without a physical path
are virtual and group by the first word of their name. A group is titled with the words its members'
names share. Hardware comes first, then virtual devices, each in order of title. The list is read
again every 2 seconds while the page is open.

A switch writes the device's `enabled` setting as a line in `~/.config/hypr/settings/devices.lua`,
then Hyprland reloads:

```lua
hl.device({ name = "at-translated-set-2-keyboard", enabled = false })
```

Turning a device back on writes `enabled = true` rather than removing the line, because Hyprland
keeps a device off after its `enabled = false` line goes away. The same file holds the per-device
settings of the This mouse only subpage on [Mouse & Touchpad](@/docs/settings-input.md).
