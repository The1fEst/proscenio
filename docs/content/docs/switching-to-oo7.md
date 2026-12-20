+++
title = "Switching to oo7"
description = "How to replace GNOME Keyring with oo7 as the keyring on Arch Linux, how to go back, and what happens to the saved passwords."
+++

The keyring is the program that owns `org.freedesktop.secrets` on the session bus, and only one can.
This page replaces GNOME Keyring with [oo7](https://github.com/linux-credentials/oo7) on Arch Linux.
The row **Unlocking the keyring with the session** in
[System › Optional features](@/docs/settings-system.md#optional-features) takes steps 2 to 4 instead.

The shell's [encrypted files](@/docs/files.md#encryption) need the key in the keyring. Keep the copy made in
step 1 until the check in step 6 passes.

## From GNOME Keyring

1. Close the programs that keep passwords, such as browsers, and copy the keyring:

   ```bash
   cp -a ~/.local/share/keyrings ~/keyrings-backup
   ```

2. Install oo7 and enable its service. Leave out `--now`: GNOME Keyring serves until the next login.

   ```bash
   sudo pacman -S oo7
   systemctl --user enable oo7-daemon
   ```

3. Remove GNOME Keyring:

   ```bash
   sudo pacman -R gnome-keyring
   ```

   When another package requires `gnome-keyring` by name, keep it and mask its units instead:

   ```bash
   systemctl --user mask gnome-keyring-daemon.socket gnome-keyring-daemon.service
   ```

4. If you log in with a password in a display manager, have that password
   [unlock the keyring](#unlocking-at-login). With automatic login, skip this step: the shell's
   [lock screen](@/docs/lock.md#the-keyring) unlocks the keyring with the password typed there.

5. Reboot and log in, or unlock the lock screen. On the first unlock, oo7 copies the entries of
   `~/.local/share/keyrings/login.keyring` to `~/.local/share/keyrings/v1/` and leaves the old file
   unchanged.

6. Check that oo7 serves the keyring. This names `oo7-daemon`:

   ```bash
   busctl --user status org.freedesktop.secrets
   ```

   **Settings › Privacy & Security** says **Encrypted with the key in your keyring** under
   [Shell data](@/docs/settings-system.md#shell-data).

Open browsers only after the keyring is unlocked. While it is locked, oo7 tells programs that an entry
does not exist instead of that it is locked
([oo7 issue 614](https://github.com/linux-credentials/oo7/issues/614)).

### Unlocking at login

The display manager's file in `/etc/pam.d`, such as `/etc/pam.d/sddm`, has lines with
`pam_gnome_keyring.so`. Below each of them, add the same line with `pam_oo7.so`. For SDDM these are
the three added lines:

```text
-auth       optional    pam_oo7.so
-password   optional    pam_oo7.so    use_authtok
-session    optional    pam_oo7.so    auto_start
```

{% <admonition kind="warning"> %}

A broken file in `/etc/pam.d` can lock you out. Copy the file to a place outside `/etc/pam.d` first,
and keep a root shell open until a login has worked. A control such as `[success=1 default=ignore]`
skips that many lines, so raise its number when an added line is among them.

{% </admonition> %}

## Going back

1. Disable oo7 and install GNOME Keyring:

   ```bash
   systemctl --user disable oo7-daemon
   sudo pacman -S gnome-keyring
   ```

2. If its units are masked, undo that:

   ```bash
   systemctl --user unmask gnome-keyring-daemon.socket gnome-keyring-daemon.service
   ```

3. Reboot.

GNOME Keyring reads its old file, so what was saved under oo7 is not in it. It is the same the other
way around: oo7 does not read the old file again once it has migrated it. To migrate it anew, stop oo7
and remove its copy, which deletes what was saved only in oo7, then reboot:

```bash
systemctl --user stop oo7-daemon
rm -r ~/.local/share/keyrings/v1 ~/.local/share/keyrings/login.keyring.migrated
```

## From another keyring

KWallet and KeePassXC can serve `org.freedesktop.secrets` too. Switch off the Secret Service of the
other program before enabling oo7. This page does not cover moving its entries.
