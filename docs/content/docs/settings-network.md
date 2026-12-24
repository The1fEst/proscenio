+++
title = "Network settings"
description = "The Wi-Fi and Network pages and their subpages, from joining networks and sharing a connection to editing NetworkManager profiles, the system proxy and the firewall."
+++

Two pages of the [settings window](@/docs/settings.md) deal with networks. **Wi-Fi** joins wireless networks
and shares a connection as a hotspot; **Network** lists wired connections, VPNs and virtual
interfaces, edits any NetworkManager profile, and leads to the proxy and firewall settings.

Everything about connections goes through NetworkManager's D-Bus interface on the system bus. The
shell keeps one copy of NetworkManager's devices, access points, active connections and profiles,
read with `GetManagedObjects` and `GetSettings` and kept current from NetworkManager's signals, so
every page follows a change as soon as NetworkManager reports it, at most four times a second. Calls
that change something let polkit ask for a password. Only **Import from a file…** runs `nmcli`.
Without NetworkManager on the system bus, Saved Networks, Hotspot, the connection editor and the VPN
and Virtual interfaces subpages show only a notice saying so, and the Network page shows that notice
above its Firewall & Proxy links.

## Wi-Fi

| Control | Does |
|---|---|
| Wi-Fi | turns the radio on or off (NetworkManager's `WirelessEnabled`) |
| Saved Networks | opens the subpage of saved Wi-Fi profiles |
| Connect to Hidden Network… | opens the subpage for joining a network that does not announce its name |
| Hotspot | opens the subpage that shares this computer's connection |

Without a Wi-Fi adapter the page says "No Wi-Fi Found", and with the radio off, "Wi-Fi Off".

While the radio is on, **Visible Networks** lists every network in range, with its signal strength
and a lock for a secured one. The list follows NetworkManager's access points as they appear, change
and disappear. The page asks every available Wi-Fi device to scan (`RequestScan`) when it opens and
every 15 seconds after that, with a spinner beside the title until a device reports a newer scan,
every request fails, or 10 seconds pass.

- **Clicking a network** joins it and waits until NetworkManager reports the connection activated
  or failed. A saved network is brought up from the profile of that name (`ActivateConnection`).
  An open network without a profile gets a new one
  (`AddAndActivateConnection`), which is deleted again when joining fails. A secured network that
  is not saved first asks for its password in the row; the password goes to
  `AddAndActivateConnection` in a new profile, WPA3 Personal (`sae`) for a network that offers
  nothing older and WPA & WPA2 Personal (`wpa-psk`) otherwise, and once the network is joined an
  older profile with the same name is deleted. When NetworkManager refuses, the row asks for the
  password again.
- **An enterprise network** (802.1X) that is not saved asks for nothing in the row: the click opens
  the connection editor on a blank WPA & WPA2 Enterprise profile named after it.
- **Disconnect**, on the joined network, brings its connection down.
- **Forget**, on a saved network, deletes its profile.

The sidebar's Wi-Fi dialog shows the same list and behaves the same way ([Sidebar](@/docs/sidebar.md)).

### Saved Networks

One card per saved Wi-Fi profile, or "No Saved Networks" when there are none. A card shows the
network's name over "Connected", "Joins on its own" or "Only when chosen", and has:

| Control | Does |
|---|---|
| Automatic | joins the network whenever it is in range (`connection.autoconnect`); one password prompt covers several toggles |
| Edit | opens the profile in the connection editor |
| Share | opens a dialog with a QR code that phones scan to join the network |
| Forget | deletes the profile |

**Share** reads the profile's password with `GetSecrets`, asking polkit for authorization only when
NetworkManager does not hand the password over without it. The dialog shows the network's name, the
code, "Scan to join this network", and the password behind an eye button that shows and hides it.
The code is drawn dark on light, with a 4-module margin, in every theme. An open network has no
password line.

The code holds `WIFI:T:<type>;S:<name>;P:<password>;H:true;;`. The type is `WPA` for WPA & WPA2 and
for WPA3 Personal, `WEP` for the WEP key the profile transmits with, and `nopass` for an open
network, which has no `P:` field; `H:true` appears only for a hidden network. A backslash goes
before each `\`, `;`, `,`, `:` and `"` in the name and the password. A name or password made only
of hexadecimal digits goes in double quotes, so that scanners do not read it as hexadecimal bytes;
a raw key (64 digits for WPA, 10 or 26 for WEP) stays bare. A network with enterprise security, a
WEP passphrase, a password that NetworkManager does not hold (a secret agent's), or a name that is
not text shows "This network cannot be put in a code" instead of a code. A refused or canceled
polkit prompt shows NetworkManager's message.

The encoder is in `src/core/qr/`: QR Code Model 2, byte mode, error correction level M, versions 1
to 40 picked by size, all eight masks scored by the standard penalty rules. The profile's share is
built in `src/platform/network/nmprofile/wireless.rs`, the dialog in
`src/panels/settings/pages/connectivity/wifi/qrdialog.rs`.

### Connect to Hidden Network

A hidden network does not announce itself, so it has to be named in full.

| Control | Does |
|---|---|
| Network name | the network's exact name |
| Password | its password; empty for an open network |
| Connect | joins it; available while a name is typed and nothing is connecting, and reads "Connecting…" meanwhile |

Enter in either field connects too, and the password field is cleared after every attempt. With an
empty password and a saved profile of that name, the saved profile is brought up. Otherwise the
network goes to NetworkManager as a profile marked hidden, and an older profile with the same name is
deleted once it joins. Afterwards a line under the button reads "Connected" or NetworkManager's
error.

### Hotspot

Other devices join this network to use this computer's internet connection. The Wi-Fi adapter
cannot join another network while it shares, so the connection to share is usually a wired one.

| Control | Does |
|---|---|
| Network name | the name other devices see; the computer's host name until a hotspot profile exists |
| Password | 8 to 63 characters |
| Band | Automatic, 2.4 GHz or 5 GHz |
| Share the connection | starts or stops the hotspot |
| Share | shown while the hotspot is active; opens the QR code dialog for the stored `Hotspot` profile |

Turning sharing on deletes every profile named `Hotspot` and starts a new one with
`AddAndActivateConnection` on the first Wi-Fi device that can be an access point: access point mode,
the name and password with WPA2 (`wpa-psk` with CCMP, or TKIP on an adapter without WPA2, and
protected management frames off), band `bg`
or `a` for a chosen band, the connection shared over IPv4 and IPv6 left off, and no joining on its
own. The switch waits until NetworkManager reports the hotspot activated or failed. Turning it off
brings `Hotspot` down. The switch shows whether that profile is active, and NetworkManager's error,
or "NetworkManager could not start the hotspot", appears under it when starting fails. The fields
start from the stored profile and its password, read with `GetSettings` and `GetSecrets`.

**Share** shows the same dialog as a saved network's [Share](#saved-networks), built from the stored
profile rather than from the fields, so it carries the name and password the running hotspot was
started with. The code is `WIFI:T:WPA;S:<name>;P:<password>;;`; the hotspot is never hidden, so it
has no `H:true`. A profile without a readable password shows "This network cannot be put in a code".

## Network

![The Network page with the wired, VPN, virtual interfaces and firewall and proxy sections](/img/screenshots/settings-network.webp)

Three sections hold NetworkManager's connections, sorted by name:

| Section | Connection types | Add buttons | Where the list is |
|---|---|---|---|
| Wired | `802-3-ethernet`, except the ports of a bridge or bond | Add wired connection | on the page |
| VPN | `vpn`, `wireguard`, `tun`, `ip-tunnel` | Add WireGuard, Add OpenVPN, Import from a file… | the **VPN** subpage (`vpnconnections`) |
| Virtual interfaces | `vlan`, `bridge`, `bond` | Add VLAN, Add bridge, Add bond | the **Virtual interfaces** subpage (`virtualconnections`) |

Under the add buttons of the VPN and Virtual interfaces sections, a link row opens the subpage with
the list. Its second line names the connections of that kind, or reads "No VPN is set up" or "No
VLAN, bridge or bond is set up". Back from the connection editor returns to the subpage the editor
was opened from.

A card shows the connection's name over "Connected · *device*" or "Not connected", an **Edit**
button that opens the connection editor, and a switch that brings the connection up or down
(`ActivateConnection` or `DeactivateConnection`) and then shows what NetworkManager reports. The
lists follow NetworkManager's changes as they happen.

Each add button opens the connection editor on a blank profile of that type.

- **Add OpenVPN** is disabled, with a tooltip saying why, unless NetworkManager's OpenVPN plugin
  (networkmanager-openvpn) is installed.
- **Import from a file…** asks `kdialog` for a WireGuard `.conf` or an OpenVPN `.ovpn` file and
  imports it with `nmcli connection import`, then opens the editor on the imported connection. An
  `.ovpn` file needs the OpenVPN plugin. NetworkManager's message appears under the buttons when the
  import fails. Without `kdialog`, or without `nmcli` (from the networkmanager package), the button
  is disabled, with a tooltip naming the missing program.

The page ends with **Firewall & Proxy**: a link row to the Firewall subpage, whose second line reads
On, Off or Not installed, and one to the Proxy subpage, whose second line names the proxy mode. This
section shows even when NetworkManager is not running.

### The connection editor

![The connection editor open on a wired connection](/img/screenshots/settings-network-connection-editor.webp)

The Connection subpage edits one NetworkManager profile. It opens from a card's **Edit** button, the
add buttons, an import, or an enterprise Wi-Fi network; its header shows the profile's name. Opened
without a profile, as a search result does, it edits NetworkManager's primary connection, else the
first active one other than loopback, or says there is nothing to edit.

A blank profile is named "Wired connection", "WireGuard", "OpenVPN", "VLAN", "Bridge" or "Bond", or
after the network for enterprise Wi-Fi, with " 2", " 3" and so on added when the name is taken.

**Reading.** The profile comes from NetworkManager's `GetSettings`, and its passwords and keys from
`GetSecrets` for each part of the profile that holds any, without asking for authorization. A part
that neither NetworkManager nor a secret agent returns secrets for counts as read and empty. When any
part could not be read that way, no secret is filled in: each secret field is empty and shows the
line "Stored and hidden. Type to replace it, or press the eye to show it". The eye button then asks
again, letting polkit ask for a password; once the secrets are read, the eye shows and hides the
text. The eye does not read them while a save or a delete runs. A Wi-Fi password or key, WireGuard
private key or preshared key, or 802.1X or OpenVPN password or private key password whose flags give
it to a secret agent shows the line "Kept by a secret agent, such as the keyring, not by
NetworkManager" instead.

**Editing and saving.** Changes go into a draft. Every text field checks its value as it is typed and
shows what is wrong under itself. The draft is kept while the editor or one of its subpages (IPv4,
IPv6, Authentication) is shown, so a change made on a subpage is still there back on the editor;
showing any other page, or closing the window, drops it.

| Button | Does |
|---|---|
| Save | available while the draft differs from the stored profile and nothing is wrong; writes the whole profile to disk with `Update2`, or with `AddConnection2` for a profile not stored yet. An active connection is then brought up again ("Saved and reconnected") |
| Revert | returns to the stored profile, and for a bridge or bond to its stored ports; for a stored profile, also available while a field holds text that is not valid, which it replaces with the stored value |
| Delete | asks first, then removes the profile, and for a bridge or bond its ports first, and goes back; a port or profile that cannot be removed stops it with the error, and what was already removed stays removed; shown on the editor itself for a stored profile |

Save, Revert and Delete are unavailable while a save, a delete or the eye's read of the secrets runs.
The whole form, its subpage links included, is unavailable while a delete runs.

When the draft holds a typed password but the stored ones were never read, saving reads them first,
letting polkit ask, so the others are kept. When that read fails, for example because the polkit
prompt is canceled, nothing is saved and the error shows under the buttons. A part of the profile
that neither NetworkManager nor a secret agent returns secrets for, or one the stored profile lacks,
does not stop the save. After a save that read them, when nothing was edited while it ran, the
secrets count as read: their fields hold them, hidden until the eye button shows them. A line under
the buttons shows "Saving…" during a save; otherwise any error from the last save, delete or password
read, until the next edit or action; otherwise the first problem; otherwise the last result, such as
"Saved".
Switching a method, security type or option rebuilds the form at the same scroll position; a field
whose typed text was invalid keeps that text and its problem while it stays on the form. Removing a
peer, Revert, or opening another page of the editor shows the last valid values again.

The form is built from these sections, depending on the profile's type:

**General**, for every profile:

| Control | Profile setting |
|---|---|
| Name | `connection.id` |
| Connect automatically | `connection.autoconnect` |
| Available to all users | off puts the current user into `connection.permissions`, keeping the connection to that account |
| Metered connection | Automatic, Yes or No (`connection.metered`); apps hold back on large downloads over a metered connection |

**Wired**: the device the profile is tied to ("Any device" or one Ethernet device), the cloned MAC
address (an address, or `preserve`, `permanent`, `random` or `stable`), the MTU (0 picks it), and
**802.1X security**, which signs in to the network port as office and campus networks ask and adds
an Authentication link row.

**Wi-Fi**: the network name (1 to 32 bytes), **Hidden network**, and **Security**: None, WPA & WPA2
Personal and WPA3 Personal with a password (for WPA & WPA2, 8 to 63 characters or 64 hexadecimal
digits), WEP with a key (5 or 13 characters, or 10 or 26 hexadecimal digits), or WPA & WPA2
Enterprise with an Authentication link row. A profile with any other kind of security keeps it and
shows a notice. The cloned MAC address and the MTU follow.

**Authentication** (the `802-1x` setting, a subpage):

| Control | Notes |
|---|---|
| Authentication | Protected EAP (PEAP), Tunneled TLS (TTLS) or TLS |
| User name | required |
| Anonymous identity, Inner authentication, Password | PEAP and TTLS; the inner method is MSCHAPv2, GTC or MD5 for PEAP, and PAP, MSCHAPv2, MSCHAP or CHAP for TTLS |
| User certificate, Private key, Private key password | TLS; the certificate and key are required |
| CA certificate | empty trusts any server |
| Server domain | `domain-suffix-match` |

A certificate field takes a path, or one picked with the folder button through `kdialog`, and stores
it as a `file://` reference. A certificate stored inside the profile is kept until a path replaces
it. Opened for a profile without 802.1X settings, the subpage goes straight back to the editor.

**WireGuard**:

| Control | Notes |
|---|---|
| Interface name | required; a blank profile takes the first free `wgN` |
| Private key | a blank profile gets one from `wg genkey`; the public key derived from it with `wg pubkey` shows below, selectable |
| Generate a new key | replaces the private key; disabled without `wg` (wireguard-tools) |
| Listen port | 0 picks one |
| MTU | 0 picks it |

**Peers** has one group per peer: its public key, endpoint (`host:port`), allowed IPs, an optional
preshared key, keepalive in seconds (0 is off) and **Remove peer**. **Add peer** adds an empty one.
A peer whose public key is changed keeps the preshared key NetworkManager stores for it.

**OpenVPN**: the gateway, the port (0 is the default, 1194), **Use TCP**, and **Authentication**:

| Kind | Fields |
|---|---|
| Certificates | CA certificate, user certificate, private key and its password |
| Password | CA certificate, user name, password |
| Password and certificates | both of the above |
| Static key | the key file, its direction, and the remote and local tunnel addresses |

Every kind except the static key adds an optional TLS authentication key (the `tls-auth` line of an
OpenVPN config) with its direction. The fields are the plugin's `vpn.data` entries, with its other
entries kept as they are, and the passwords its `vpn.secrets`, stored by NetworkManager.

**VPN**, for other VPN plugins: the plugin's name and a field for each entry of its `vpn.data`.

**VLAN**: the parent device (a blank profile takes the first Ethernet device), the VLAN ID from 1 to
4094, and the interface name, which NetworkManager picks when it is empty.

**Bridge** and **Bond**: the interface name (a blank profile takes the first free `brN` or `bondN`);
**Spanning tree (STP)** for a bridge, on for a blank one; **Mode** for a bond: Active backup, Round
robin, XOR, Broadcast, 802.3ad (LACP), Adaptive transmit or Adaptive load balancing, with link
monitoring (`miimon=100`). **Ports** has a switch per Ethernet device. Saving brings the port
profiles in line with the switches: a joining device gets an Ethernet profile named
"*interface* port *device*", with the controller's UUID as its `connection.master` and no IP settings;
a device switched off loses its port profile; ports take the controller's **Connect automatically**.
Ports that name the controller by interface name, as another program may write them, are listed with
the others, and renaming the interface changes them to name it by UUID. When a port cannot be added,
removed or updated, the save shows the error and Save stays available to try the ports again. After a
rename whose ports could not all be updated, every save tries the ports still on an old name, until
one save completes every port change. Under NetworkManager's default polkit rule one password prompt
covers a whole save, ports included. When the stored ports cannot be listed, the editor shows the
error instead of the form.

An interface name, wherever the editor asks for one, has at most 15 characters and no spaces or
slashes.

**IPv4** and **IPv6** are subpages, reached from link rows that show the current method:

| Control | Notes |
|---|---|
| Method | Automatic, Automatic DHCP only (IPv6), Manual, Link-local only, Shared with other computers, Disabled |
| Addresses, Gateway | Manual; addresses separated by commas, each with its prefix length, such as `192.168.1.10/24` |
| DNS | Automatic DNS (automatic methods), the DNS servers and the search domains |
| Routing | Automatic routes (automatic methods), and **Only for its own network** (`never-default`), which keeps the connection from becoming the default route |
| Routes | separated by commas and written like `ip route`: `10.0.0.0/8 via 192.168.1.1 metric 100` |
| Privacy extensions | automatic IPv6 only: Default, Off, Prefer the fixed address, Prefer a temporary address |

Link-local and Disabled show only the method. Addresses and routes are written as `address-data` and
`route-data`, and DNS servers as `dns`, or as `dns-data` for servers that are not plain addresses.

Parsing and writing profiles lives in `src/platform/network/nmprofile/`, the profile and secret calls
in `src/services/network/nmsettings.rs`, and the shared NetworkManager state with its signals and the
activation calls in `src/services/network/networkmanager/`.

### Proxy

The Proxy subpage sets the system proxy that GTK apps, apps built on KIO, and programs reading the
usual proxy variables follow. It needs the `org.gnome.system.proxy` settings schema
(gsettings-desktop-schemas); without it the page is only a notice.

| Control | Does |
|---|---|
| Proxy | Off, Automatic or Manual |
| Configuration script | Automatic: the address of a proxy configuration script; empty finds the proxy on the network (WPAD) |
| HTTP proxy, HTTPS proxy, SOCKS proxy | Manual: each a host, a port (0 to 65535), a username and a password |
| Use the HTTP proxy for HTTPS too | Manual: hides the HTTPS proxy and uses the HTTP one for both |
| Not for these hosts | Manual: host names, domains such as `.example.org` and networks such as `10.0.0.0/8`, separated by commas |

The settings themselves live in `org.gnome.system.proxy`; the usernames and passwords live in the
Secret Service, one item each with the attributes `application proscenio`, `proxy` (`http`, `https`
or `socks`) and `field` (`user` or `password`), stored and read with `secret-tool`. The page fills in
once those are read.

A change is written 800 ms after the last one, or when the page closes, to every place apps look:

- `org.gnome.system.proxy` and its `http`, `https` and `socks` children. The HTTP username and
  password also go to `use-authentication`, `authentication-user` and `authentication-password`.
- `[Proxy Settings]` in `~/.config/kioslaverc`: `ProxyType` (0 off, 1 manual, 2 a script, 3 WPAD),
  `Proxy Config Script`, `httpProxy`, `httpsProxy`, `socksProxy` and `NoProxyFor`.
- The Secret Service items whose value changed, and only those, since storing into a locked keyring
  brings up its prompt.
- `http_proxy`, `https_proxy`, `all_proxy` (as `socks5://`) and `no_proxy`, in lower and upper case,
  as URLs with the username and password before the host. They are never written to a file:
  Hyprland gets them as `hl.env` calls through `hyprctl eval`, the systemd and D-Bus activation
  environment through `dbus-update-activation-environment --systemd`, and the shell its own
  environment, so whatever any of them starts next has them. Outside Manual they are set empty.

When the shell starts in Manual mode it reads the passwords and sets the variables again, since
nothing keeps them across sessions. The writer is `src/platform/network/proxy.rs`.

### Firewall

The Firewall subpage drives `ufw`; without it the page is only a notice. It reads the state without
root: `ENABLED` in `/etc/ufw/ufw.conf`, `DEFAULT_INPUT_POLICY` in `/etc/default/ufw`, and the rules
in `/etc/ufw/user.rules` and `user6.rules`.

| Control | Does |
|---|---|
| Firewall | turns `ufw` on (`ufw --force enable`, and `systemctl enable ufw.service` so it starts with the system) or off |
| Incoming connections no rule allows | Block drops them silently, Refuse tells the other side they were turned away, Allow lets them in (`ufw default <policy> incoming` with `deny`, `reject` or `allow`) |

The **Rules** link row, below **Add a rule**, opens the Rules subpage. Its second line gives the
titles of the rules, such as "Allow 22/tcp", or reads "No rules yet", and follows every change. The
subpage lists the incoming rules that apply to any local address, the IPv4 and IPv6 copies of a rule
once, as "Allow 22/tcp" over "from anywhere" or "from 10.0.0.0/8" and the rule's comment, each with
a remove button; "No rules yet" stands in for none. An application profile, or "every port", stands
in for the port where that is what the rule names. The subpage reads the files when it opens, and
shows the error of a refused removal above the list. The page and the subpage share one state, so a
change made on one shows on the other.

**Add a rule**:

| Field | Notes |
|---|---|
| Action | Allow, Deny, Reject or Limit; Limit allows a connection but refuses an address that opens six or more within 30 seconds |
| Protocol | TCP and UDP, TCP, or UDP |
| Port | a port, a range or a list, such as `22`, `6000:6007` or `80,443`; a list holds at most 15 ports, a range counting as two |
| From | one address or network the connections come from, such as `192.168.1.0/24`; empty is anywhere |
| Comment | without single quotes or line breaks |

A rule needs a port or a source, and a range or a list needs TCP or UDP. A refused rule shows why; an
accepted one clears the fields.

Every change runs `pkexec proscenio firewall …` with `enable`, `disable`, `default POLICY`, or `add`
or `delete` and the rule. That command checks its arguments again and runs `ufw` with them directly,
never through a shell ([polkit](@/docs/polkit.md)). The page reads the files again afterwards, and `ufw`'s
error, if any, appears under the switch and under the form, and above the list on the Rules
subpage. The code is in `src/platform/network/firewall.rs`.
