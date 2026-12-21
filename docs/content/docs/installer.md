+++
title = "Installing Arch Linux"
description = "The installer in installer/ that puts Arch Linux with proscenio on a disk from the Arch Linux ISO, or encrypts an installed Arch Linux in place, and what it sets up."
+++

`installer/` holds an installer that puts Arch Linux with proscenio, its login screen and, by default,
the [encrypted home](@/docs/encrypted-home.md) on a disk. From the [Arch Linux ISO](https://archlinux.org/download/),
started in UEFI mode and connected to the network, as root:

```bash
curl -fsSLO https://raw.githubusercontent.com/The1fEst/proscenio/main/installer/install-arch.sh && bash install-arch.sh
```

A menu lists everything that can be chosen, with a value filled in wherever there is a sensible one. Only
the disk and the user are required. `/` searches the keyboard layouts, languages, time zones and drivers;
time zones are also found by their offset, such as `+5`. Nothing is written before the recovery key and
the summary are confirmed, the summary with the name of the disk to erase or with `yes` for free space.

| Option | What it does |
|---|---|
| `--dry-run` | shows the whole menu on any Arch Linux computer with `python-textual`, then prints the commands of each step without running them |
| `--ascii` | draws the menu without line and block characters |
| `--answers FILE` | installs or encrypts in place without the menu; `--help` describes the file |

`install-arch.sh` downloads `installer/` and `packaging/` of `main` of the proscenio repository, and the
installed shell is built from the same branch. `PROSCENIO_URL` and `PROSCENIO_BRANCH` in the environment
name another repository and branch, for both; the shell's own update later builds `main` of
`The1fEst/proscenio` again. Run from a clone, `install-arch.sh` uses the `installer/`
beside it and still builds the shell from those two. The log is `/var/log/install-arch.log`, on the ISO
and in the new system. An installation from the menu goes on when the connection to the terminal is lost.

Before the disk is touched it ranks the mirrors with `rate-mirrors`, except with a [kernel of Omarchy](#kernels),
and `pacstrap` is tried three times.

It installs to a whole disk or into the largest free space of a GPT disk, where it leaves the existing
partitions as they are. Either needs 41 GiB, 31 GiB without a home partition. The system beside it starts
from the boot menu of the firmware, not from that of systemd-boot. If the installation into free space
fails, it removes the partitions it added.

| Part | Setup |
|---|---|
| EFI system partition | 1 GiB on `/efi`, with systemd-boot and a unified kernel image, `EFI/Linux/arch-<kernel>.efi` |
| Kernel | `linux`, or one of the [others](#kernels) |
| System partition | btrfs on LUKS2: `@` on `/`, `@log` on `/var/log`, `@pkg` on `/var/cache/pacman/pkg` and `@swap` with the swap file. 100 GiB, or half of a disk smaller than 200 GiB, and 30 GiB at least |
| Home partition | btrfs on LUKS2, the home of the user on the rest of the disk |
| Firmware | `linux-firmware`, and its Marvell, Mellanox, Netronome, LiquidIO or QLogic package when a kernel module of the ISO asks for it |
| Desktop | proscenio and the packages its features use, see [The desktop](#the-desktop) |
| Login | the proscenio [login screen](@/docs/login-screen.md) on greetd |
| Applications | [what the menu offers](#applications), such as printing and the firewall |
| Hibernation | works when the swap file holds the memory in use, with an NVIDIA card also its video memory; not with `linux-hardened`, `linux-cachyos-eac`, or a kernel of Omarchy with Secure Boot on |
| Users | the user is in `wheel` and uses sudo with a password; root is locked unless it gets a password |

A Wi-Fi hotspot needs two more rules, with the name of the Wi-Fi device for `wlan0`:
`sudo ufw allow in on wlan0 proto udp to any port 53,67` and `sudo ufw route allow in on wlan0`.

The table shows the partitions of `home with your password`. The other choices of
[encryption](#what-the-encryption-protects) have one partition for everything, with `@home` on `/home` as
another subvolume.

## The desktop

The installer builds the shell in the new system, as the new user:

1. `paru` from the AUR, with `makepkg -si`.
2. The dependencies of `packaging/PKGBUILD`, with `paru -S --needed --asdeps`, then the shell itself with
   `makepkg -Afsi` in `~/.cache/proscenio/package`, where the shell's own
   [update](@/docs/settings-system.md#updates) builds it later. Both build in
   `~/.cache/proscenio/package/build` and keep it, so an update reuses the compiled dependencies.
   The build starts over when `Cargo.lock`, the Rust compiler or `RUSTFLAGS` change. The `PKGBUILD` there takes the shell from
   `PROSCENIO_URL` at `PROSCENIO_BRANCH` until that update replaces it.
3. As root, `/usr/lib/proscenio/proscenio-packages set-up <user> ddcutil oo7 greetd`, which sets up the
   rows **Brightness of external monitors**, **Unlocking the keyring with the session** and **The
   proscenio login screen** of [Optional features](@/docs/settings-system.md#optional-features), the same way
   that page does, except that `i2c-dev` loads from the first start.
4. `systemctl --user enable oo7-daemon.service`.
5. The Hyprland plugin `proscenio_hyprland`, which draws the [title bars](@/docs/title-bars.md#installing):
   `hyprpm update`, `hyprpm add https://github.com/The1fEst/proscenio` and `hyprpm enable proscenio_hyprland`,
   the commands of its **Install** button on a system without the repository. The plugin comes from the default
   branch of that repository, whatever `PROSCENIO_URL` and `PROSCENIO_BRANCH` are. The first command that fails
   ends the step. `hyprpm` runs its root steps with `sudo`. No Hyprland runs during the installation, so the
   commands run with `XDG_RUNTIME_DIR` set to a new folder in `/var/tmp`, removed afterward, and
   `HYPRLAND_INSTANCE_SIGNATURE` set to `install-arch`, whose socket answers `j/version` with the output of
   `Hyprland --version-json`, other `j/` queries with `[]` and commands with nothing. The shell loads the plugin
   at the first login. When the step fails, the installation goes on without the plugin, and its last message
   says that **Appearance › Windows › Title bars** in the settings installs it.

`pacstrap` installs, besides the base system and the kernel, the packages of most optional features
of the shell: `bluez`, `bluez-utils`, `cava`, `ddcutil`, `efibootmgr`, `evolution-data-server`,
`ffmpeg`, `geoclue`, `greetd`, `grim`, `hypridle`, `hyprlock`, `hyprpicker`, `imagemagick`, `kdialog`,
`kitty`, `libjpeg-turbo`, `libqalculate`, `networkmanager`, `noto-fonts`, `oo7`, `pipewire`,
`pipewire-pulse`, `power-profiles-daemon`, `qt6-wayland`, `satty`, `slurp`, `ufw`, `upower`,
`wf-recorder`, `wireguard-tools`, `wireplumber`, `wl-clipboard`, `xdg-desktop-portal-gtk` and
`xdg-desktop-portal-hyprland`. The others, such as Flatpak or EasyEffects, are a click away in
Optional features.

Without dotfiles, Hyprland writes its own example config, `~/.config/hypr/hyprland.lua`, at its first
start, and the shell adds the loading of its settings to it.

With either choice of dotfiles, keyboard layouts other than plain `us` go to
`~/.config/hypr/settings/keyboard.lua`.

### Dotfiles

The menu row `Dotfiles` and the name `DOTFILES` of the answers file add configs from another
repository on top:

| Choice | What it adds |
|---|---|
| `none`, the default | nothing |
| `hypr-dots` | [hypr-dots](https://github.com/The1fEst/hypr-dots), cloned into `~/.local/share/hypr-dots`, whose `install.sh all` installs its configs, the apps they use and its meta package. `HYPR_DOTS_URL` and `HYPR_DOTS_BRANCH` in the environment name another repository and branch |

## Applications

The menu row `Applications` and the names `APPLICATIONS` and `FONTS` of the answers file choose these:

| Choice | On by default | What it adds |
|---|---|---|
| Bluetooth | yes | the service of `bluez` runs; without it, it stays off |
| Print service | yes | `cups`, started when something prints, with `system-config-printer` and `cups-pk-helper` to add a printer; `avahi` and `nss-mdns` find printers that need no driver |
| Firewall | yes | `ufw` on, which denies incoming connections apart from its default exceptions, such as ping and the replies of the printer search; `sudo ufw allow <port>` lets more in. Without it `ufw` stays installed and off |
| Additional fonts | none | `ttf-liberation` and `ttf-dejavu`, each on its own |

Sound (PipeWire) and `noto-fonts` are always installed.

## Kernels

| Kernel | What it is for | NVIDIA driver |
|---|---|---|
| `linux` | every computer | `nvidia-open` |
| `linux-lts` | few changes and long support | `nvidia-open-lts` |
| `linux-zen` | a desktop that answers quickly, games | `nvidia-open-dkms`, built on the computer at each update |
| `linux-hardened` | more protection against attacks, at some speed | `nvidia-open-dkms`, built on the computer at each update |
| `linux-cachyos` | a desktop and games, with the patches of CachyOS | `linux-cachyos-nvidia-open` |
| `linux-cachyos-eac` | games with [Easy Anti-Cheat](#easy-anti-cheat) | `linux-cachyos-eac-nvidia-open` |
| `linux-cachyos-lts` | the same patches on the long-term kernel | `linux-cachyos-lts-nvidia-open` |
| `linux-omarchy` | a desktop that answers quickly, with the patches of Omarchy, the BORE CPU scheduler and the ADIOS I/O scheduler | `linux-omarchy-nvidia-open` |
| `linux-omarchy-eevdf` | the same patches with EEVDF, the CPU scheduler of Linux itself | `linux-omarchy-eevdf-nvidia-open` |
| `linux-omarchy-muqss` | the same patches with the MuQSS CPU scheduler, without sched_ext | `linux-omarchy-muqss-nvidia-open` |

`linux-hardened` is built without hibernation and lets only root create user namespaces, which the sandboxes
of Flatpak and Steam need. `kernel.unprivileged_userns_clone=1` in a file in `/etc/sysctl.d` allows them.

The kernels of CachyOS come from its repositories, which the installer also adds to the new system, above
those of Arch Linux. They replace many packages of Arch Linux, `pacman` among them, with builds for the CPU:

| CPU | Repositories |
|---|---|
| AMD with AVX-512, Zen 4 and newer | `cachyos-znver4`, `cachyos-core-znver4`, `cachyos-extra-znver4`, `cachyos` |
| x86-64-v4 | `cachyos-v4`, `cachyos-core-v4`, `cachyos-extra-v4`, `cachyos` |
| x86-64-v3 | `cachyos-v3`, `cachyos-core-v3`, `cachyos-extra-v3`, `cachyos` |
| older | `cachyos` |

The packages have to be signed. The key that the installer trusts for them is
`882DCFE48E2051D48E2562ABF3B607488DB35A47`. `Architecture` in
`/etc/pacman.conf` names the architectures of these repositories. A disk moved to a computer with an older CPU
does not start there.

With a kernel of Omarchy the whole system comes from Omarchy, as on Omarchy itself:

| Repository | Server |
|---|---|
| `[omarchy]`, above `[core]` | `https://pkgs.omarchy.org/stable/$arch` |
| `[core]`, `[extra]`, and `[multilib]` once it is turned on | `https://stable-mirror.omarchy.org/$repo/os/$arch`, Omarchy's snapshot of Arch Linux |

The snapshot server is the only line of `/etc/pacman.d/mirrorlist` in the new system, and the mirrors are not
ranked. On the ISO, the check before the disk is touched and `pacstrap` use these repositories through
`/run/install-arch/omarchy/pacman.conf`. Updates come from the snapshot, not from the current Arch Linux.
Omarchy's builds replace those of Arch Linux, among them `hyprland`, `aquamarine`, `mesa`, `libinput`, `greetd`
and `nvidia-utils`, and are built against the snapshot, so Arch Linux's own mirrors in the mirror list do not
fit them.

The packages have to be signed. The installer reads the keys of `pkgs@omarchy.org` from its Web Key Directory,
trusts the two that `omarchy-keyring` lists, `40DFB630FF42BCFFB047046CF0134EE680CAC571` and
`0C370F6E842C95CE724A651F8421F6BC798B6132`, and then installs `omarchy-keyring`.

With Secure Boot on, the kernels of Omarchy lock themselves down: they load only kernel modules signed by
Omarchy, so no DKMS, and cannot hibernate.

## Easy Anti-Cheat

`linux-cachyos-eac` is for games that only accept a computer with Secure Boot, a TPM 2, the IOMMU and a kernel
and boot loader signed by CachyOS. The installer refuses it without a TPM 2 and turns Secure Boot on with it.
When the IOMMU is off in the firmware, it says so at the end.

| Part | Setup |
|---|---|
| EFI system partition | on `/boot`, with the kernel and the initramfs as separate files and the entry `loader/entries/linux-cachyos-eac.conf`, where the kernel parameters are |
| Boot loader | `systemd-boot-cachyos-signed`, also for later updates |
| Secure Boot keys | those of this computer, Microsoft's and that of CachyOS, enrolled with `sbctl enroll-keys --microsoft --custom` |
| Kernel | lockdown, only modules signed by CachyOS, so no DKMS, and no hibernation |

`sbctl verify` lists the kernel and the boot loader as not signed, since it looks for the keys of this
computer. Do not sign them with `sbctl`, Easy Anti-Cheat then refuses them.

The initramfs and the boot entry are not signed. A thief who has the whole computer can change them, and the
TPM then opens to them what it opens without a password, even with Secure Boot on. With
`home with your password` the home stays closed, but the hash of the password can be read and tried out.

`systemd-boot-cachyos-signed` needs exactly the release of systemd that it was built from. When Arch Linux has a
newer one, `pacman -Syu` refuses the update until CachyOS has built the boot loader again.

## What the encryption protects

| Encryption | `ENCRYPTION` | Partitions beside the ESP | What opens them |
|---|---|---|---|
| home with your password | `home` | system and home, both LUKS2 | the TPM 2 the system at the start, the password of the user with the TPM 2 the home at the login |
| whole disk, opens by itself | `tpm` | one, LUKS2 | the TPM 2 at the start |
| whole disk, password at every start | `password` | one, LUKS2 | the disk password, which is that of the user unless another one is set |
| none | `none` | one, not encrypted | nothing is needed |

The first two need a TPM 2. With one, `home with your password` is the default, without one
`whole disk, password at every start`.

| Who has | home with your password | opens by itself | password at every start | none |
|---|---|---|---|---|
| the disk alone | reads nothing | reads nothing | has to guess the disk password | reads everything |
| the whole computer, Secure Boot on, but not with `linux-cachyos-eac` | gets as far as the login screen | gets as far as the login screen | has to guess the disk password | reads everything |
| the whole computer, Secure Boot off or `linux-cachyos-eac` | reads the system, not the home | reads everything | has to guess the disk password | reads everything |

- **The system partition** has the programs, the logs, the saved Wi-Fi passwords, the hash of the password and
  the swap file. Without Secure Boot a thief can start something else that asks the TPM for its key. The
  TPM slows down guessing the password of the home, but the hash of it can be tried out at full speed.
- **Replaced boot files**: without Secure Boot, and with `linux-cachyos-eac` even with it, someone who had the
  computer for a while can leave boot files there that record the password.
- **Hibernated**: the swap file holds the memory, with the key of an open home in it, and opens with the rest of
  the system. Where the TPM does that, shut the computer down or log out where it matters.
- **Not protected while running or asleep**: the keys of the open partitions are in memory. The lock screen
  guards the session, not the keys.

The recovery key opens every encrypted partition without the password and the TPM: the disk at the start,
when the TPM refuses, and the home at the login screen. It cannot be shown after the installation, so write
it down and keep it away from the computer.

The home is opened by `pam_proscenio_home.so` in `/etc/pam.d/greetd`, `/etc/pam.d/login` and
`/etc/pam.d/passwd`, which also moves it to a new password. pacman keeps these edited files on an update
and puts a changed packaged one beside them as `.pacnew`: keep the `pam_proscenio_home.so` lines when
merging it, and remove them before removing proscenio.

The kernel parameters are in `/etc/kernel/cmdline`, for `linux-cachyos-eac` in the `options` line of
`/boot/loader/entries/linux-cachyos-eac.conf` instead.

A partition that the TPM opens by itself is pinned to its volume key by the parameter `fixate-volume-key=`,
so that the TPM opens nothing after someone has put another partition in its place. After
`cryptsetup reencrypt` the value is another one.

Discards stay off on an encrypted disk: the SSD is not told which blocks are free, since that would show an
attacker how full the disk is. To turn them on for the system, edit the kernel parameters and run
`sudo mkinitcpio -P`: append `,discard` to the value of `rd.luks.options`, or add `rd.luks.options=discard` where
there is none. Without encryption btrfs turns them on by itself.

## Encrypt an installed Arch Linux in place

On the same menu a disk with an installed Arch Linux also offers `encrypt in place`. It gives that system
the partitions and the login described above, with `home with your password`, and keeps its packages,
settings and files. Copy the files you cannot lose to another disk first, and detach that disk if it is a
clone.

Everything else is refused with the reason:

- UEFI, a TPM 2, and a GPT disk with two partitions: the EFI system partition on `/boot`, with
  systemd-boot and unified kernel images, and btrfs on this one partition with `@`, `@home`, `@log` and `@pkg`
- one mkinitcpio preset and one user, with a password and the home in `/home`
- no other disk that needs a file of the home or a kernel parameter to open: use `/etc/crypttab` with a key
  outside the home
- the proscenio login screen: install proscenio, check **The proscenio login screen** in
  [Optional features](@/docs/settings-system.md#optional-features), restart and log in once
- no hibernated system

Run `sudo pacman -S tpm2-tss` before, with `sbctl` added to use Secure Boot. No package is installed on the
way.

| Step | What happens | After an interruption |
|---|---|---|
| Reading every block of the old system | a btrfs scrub and a read of the whole partition, which stop at a damaged file or sector | the old system starts, the installer begins anew |
| Making room, encrypting the new system partition | the old swap file is deleted, btrfs and its partition shrink, a LUKS2 partition is added behind them and cleared of old contents | the same, the old system has no swap |
| Copying, comparing and setting up the system | `@`, `@log` and `@pkg` are copied and compared by checksum, a kernel image is built for a test | the same |
| Preparing the home | a snapshot of `@home` becomes `@home-<user>`, with the files of the user at its root | the same |
| Encrypting the home | the old boot files are deleted, then `cryptsetup reencrypt` encrypts the partition where it is. **From here there is no way back** | only the ISO starts: run the installer again, it goes on with the recovery key, or begins anew if the encryption had not started |
| Checking the encrypted home, installing the boot loader | the keys are enrolled and tried, the home is scrubbed and compared. If that finds damage, the old subvolumes stay | the same |
| Setting up Secure Boot, removing the old system | `@`, `@home`, `@log` and `@pkg` are deleted | run the installer again, it finishes with the recovery key and the first answer about Secure Boot. Turn Secure Boot off in the firmware if the ISO does not start |

What differs afterwards:

- The EFI system partition is on `/efi`, the kernels are in `/boot` on the encrypted system partition.
- `/etc/fstab` and `/etc/kernel/cmdline` keep the entries and parameters that do not concern the old
  partitions. The hooks of mkinitcpio are in `/etc/mkinitcpio.conf.d/zz-install-arch.conf`; the modules,
  binaries and files of `/etc/mkinitcpio.conf` stay.
- Disks mounted inside the home are in `/mnt/<name>`, with links at their old places.
- Lingering is off for the user, since nothing can run from a closed home.
- The subvolumes `/var/lib/machines` and `/var/lib/portables` are plain directories.

To give up while the old system still starts, delete the partition named `System (copying)`, grow the second
partition to the end of the disk and run `sudo btrfs filesystem resize max /`. The swap file has to be
made again, and a subvolume `@home-<user>` can be deleted.

Without the menu the answers file has these lines, and the same file goes on after an interruption:

```
DISK=nvme0n1
DISK_SPACE=installed
SYSTEM_GIB=230
SWAP_GIB=64
USER_PASSWORD=the present password of the user
RECOVERY_KEY=eight groups of eight letters of cbdefghijklnrtuv, joined by hyphens
SECURE_BOOT=no
```

## Secure Boot

When asked for, the installer creates keys with `sbctl` and signs the boot loader and the kernel image,
which pacman hooks repeat after updates. Those of `linux-cachyos-eac` keep the signature of CachyOS. If the
firmware is in setup mode, it enrolls the keys together with Microsoft's. Otherwise two steps are left:

1. Delete the Secure Boot keys in the firmware settings, which puts it into setup mode.
2. Run `sudo sbctl enroll-keys --microsoft` in the new system, with `--custom` added for
   `linux-cachyos-eac`. Reboot and turn Secure Boot on in the firmware if it is still off. If `sbctl` names
   immutable files, run `sudo chattr -i` on them first.

When the TPM opens the system, `secure-boot-binding.service` then binds the key of the system partition to
PCR 7, the state of Secure Boot, at the first start with Secure Boot on. From then on the TPM refuses the
key when Secure Boot is off or its keys change, and the start asks for the recovery key. After a wanted
change, such as an update of the firmware or of its list of revoked boot loaders, bind it again with the
recovery key:

```bash
sudo systemd-cryptenroll --tpm2-device=auto --tpm2-pcrs=7 --tpm2-public-key= --tpm2-pcrlock= \
  --wipe-slot=tpm2 "$(sudo cryptsetup status cryptroot | awk '$1 == "device:" { print $2 }')"
```

The same command binds it when Secure Boot was not chosen in the installer and is turned on later.

The unsigned boot loader of another Linux on the machine stops starting once Secure Boot is on. New
Secure Boot keys can make BitLocker ask for its recovery key at the next start of Windows.

## Tests

The tests of the installer are the `test_*.py` files in `installer/`, which `python -B -m unittest` runs
from that folder. Those of the menu need `python-textual`. Two of them run a whole installation and a
whole encryption in place through `dry-run.sh`, which prints the commands instead of running them; they
need a disk in `/sys/block` to name. The `installer` workflow runs them on GitHub in an Arch Linux
container whenever `installer/` or `packaging/` changes.
