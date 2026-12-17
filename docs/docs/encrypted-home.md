---
title: Encrypted home
sidebar_label: Encrypted home
description: How a home on its own LUKS2 partition opens with the login password and closes after logout, the files and PAM lines it needs, the recovery key, and what stays readable.
---

# Encrypted home

A user's home can be a LUKS2 partition of its own that the login password opens. The partition has
two key slots:

- **TPM2 with a PIN**, the PIN being the login password. The TPM limits how often a wrong PIN can be
  tried, and the slot works on this computer only.
- **A recovery key**, 64 letters in eight groups, which opens the partition without the TPM.

The package ships the parts that open, close and re-key such a home. Nothing uses them until a user
has a file in `/etc/proscenio/homes` and the PAM services have the [lines below](#pam).

## How it works

| When | What happens |
|---|---|
| Login | Once `pam_unix` has accepted the password, `pam_proscenio_home.so` opens the partition with it and mounts the home. A home that is already open stays as it is |
| Password change | After `passwd` has set the new password, the module enrolls it in the TPM slot. The old slot is wiped once the new one is written |
| Logout | About ten seconds after the last session has ended, systemd stops the user's systemd manager, kills what is left of its services and stops `user-runtime-dir@<uid>.service`. `proscenio-encrypted-home close` then ends the programs that still use the home, unmounts it and locks the partition. A login before that keeps the home open |

The login fails when the home cannot be opened, so a session never starts on the empty directory
below the mount point. A login that is refused after the password was accepted, for an expired
account for example, leaves the home open until the next logout or shutdown.

### Programs that outlive the logout

Programs that a user leaves running in a session, such as `tmux` or one started with `nohup`, run on
while the user has another open session. Ten seconds after the last one has been logged out,
`proscenio-encrypted-home-logout@<uid>.service` stops what is left of the user's sessions, and the
logout goes on as above. Users without an encrypted home keep such programs.

A program of any user, `root` and system services included, is ended when the home cannot be
unmounted or its partition cannot be locked because of it. That is a program whose working directory,
root directory, executable, an open file or a mapped file is in the home or on a file system mounted
below it, or one whose mount namespace keeps the home mounted. It gets `SIGTERM` and, five seconds
later, `SIGKILL`. `journalctl -u user-runtime-dir@<uid>.service` lists the name and the PID of each
one.

A service with `Restart=always` starts again and then finds an empty directory in place of the home.
What it writes there is not encrypted, so keep system services out of the home.

The home stays open, and the same journal says so, when the cause is nothing that can be ended this way.
Examples are a swap file or a loop device in the home, an overlay file system built on it, a socket in
it that a program outside the user's sessions listens on, a program that reads the partition itself or
survives `SIGKILL`, one with its own mount namespace and root directory, and a file that is still open
after `umount --lazy`.

Leave [lingering](https://www.freedesktop.org/software/systemd/man/latest/loginctl.html) off for a
user with an encrypted home: with it, the user's systemd manager starts before the home is open and
runs on after logout, so the home is never closed and no leftovers are ended.

### When the password does not open the home

A password set by `root` with `passwd`, or for another user with **Set password…** in the
[settings](settings-system.md), changes the login password only. The next login asks for the previous
password or the recovery key, up to three times, opens the home with it and enrolls the login
password in place of the old one.

After a mainboard change or a cleared TPM, the recovery key opens the home the same way, and the
login password is enrolled in the new TPM.

Too many wrong passwords lock the TPM for a while. The login says so and asks for the recovery key,
which works while the TPM is locked. The login password cannot be enrolled until the lock ends.

`journalctl -g pam_proscenio_home` shows why a home did not open or a password was not enrolled.

## Files

| Path | What |
|---|---|
| `/etc/proscenio/homes/<user>` | The UUID of the user's LUKS partition on one line, and nothing else. The folder has mode 755, the file 644 |
| `/usr/lib/security/pam_proscenio_home.so` | The PAM module |
| `/usr/lib/proscenio/proscenio-encrypted-home` | The helper that closes a home: `close <uid>`. systemd runs it after the logout, and it ends every program that uses the home |
| `/usr/lib/systemd/system/user-runtime-dir@.service.d/proscenio-encrypted-home.conf` | Runs the helper once the user's sessions and systemd manager are gone |
| `/usr/lib/systemd/system/proscenio-encrypted-home-logout@.service` | Runs `proscenio-encrypted-home watch <uid>` from the first login to the logout, which ends the leftovers of the user's sessions once all of them are closed |
| `/run/proscenio-home-<user>.lock` | Keeps two logins, or a login and a logout, from working on one home at the same time |

The open partition is `/dev/mapper/home-<user>`. `/etc/fstab` mounts it on the home directory that
`/etc/passwd` names, with `noauto`:

```text
/dev/mapper/home-bea /home/bea btrfs noauto,noatime,compress=zstd,nodev,nosuid 0 0
```

A file system mounted below the home is unmounted at logout, and so is a directory of the home that is
mounted somewhere else. Neither is mounted again at the next login.

The path of the home directory and the username may hold letters, digits, `-`, `_` and `.`. The
username starts with a letter, a digit or `_` and has 64 characters at most.

The module and the helper run `systemd-cryptsetup`, `systemd-cryptenroll`, `systemctl`, `loginctl`,
`umount` and `unix_chkpwd`. The TPM needs the `tpm2-tss` package.

## PAM

The package does not edit `/etc/pam.d`. Remove these lines before removing the package: a login
whose PAM service names a missing module fails.

In `/etc/pam.d/greetd` and `/etc/pam.d/login`, put one line before and one after both the `auth` line
and the `session` line that include `system-local-login`:

```text
auth       requisite    pam_faillock.so preauth
auth       include      system-local-login
auth       requisite    pam_proscenio_home.so

session    requisite    pam_proscenio_home.so
session    include      system-local-login
session    requisite    pam_proscenio_home.so
```

- `pam_faillock` ends the login of a locked account here. The same line in `system-auth` lets the
  right password through to the module, which would open the home of an account that stays locked.
- `auth` needs `include`, not `substack`, above it. `include` ends the login at a wrong password, so
  the TPM never sees one.
- `requisite` makes a home that stays closed end the login, and lets users without an encrypted home
  pass.
- Lines that unlock a keyring come after these, since the keyring is in the home.
- The `session` lines refuse a session whose home was closed between the password check and the
  session's start. The first one does so before the user's systemd manager starts. The second one
  catches a home that the previous logout closes while logind sets up the new session. logind
  then keeps a manager that started without the home for ten seconds, so wait half a minute before
  logging in again.

In `/etc/pam.d/passwd`, and in `/etc/pam.d/login` for a password that has expired, add one line after
the `password` line:

```text
password   include      system-auth
password   optional     pam_proscenio_home.so
```

In `/etc/pam.d/login` the line above it includes `system-local-login` instead.

A service without these lines, such as `sshd`, does not open the home. The two `session` lines alone
make it refuse a user whose home is closed or is being closed. They also make sure that the programs
left over from its sessions are ended after the logout.

## What stays readable

Only the home is behind the password. Everything outside it, such as `/etc`, `/var`, the installed
programs, the journal and swap, is as readable as the system partition. When the TPM opens that
partition without a question, the computer starts as far as the login screen for anyone who turns it
on.

Locking the screen and sleep leave the home open and its key in memory. Hibernation writes the
memory, key included, to swap, so swap has to be encrypted.
