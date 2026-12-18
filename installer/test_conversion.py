import json
import os
import shutil
import ssl
import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

from answers import GIB, MIB, InstalledSystem
from conversion import (
    Account,
    MovedMount,
    Phase,
    UnsupportedSystemError,
    check_home_directory,
    check_subvolumes,
    copy_protection,
    create_no_cow_entries,
    find_differences,
    find_encryption_state,
    find_layout,
    inspect_system,
    is_no_cow,
    is_password_of,
    link_moved_mounts,
    move_home_to_root,
    read_account,
    replace_hooks,
    rewrite_command_line,
    rewrite_fstab,
    rewrite_preset,
)
from test_installation import DIRECTORY, GREETD_PAM, LOGIN_PAM, PASSWD_PAM, RECOVERY_KEY, run_bash

ESP = "C12A7328-F81F-11D2-BA4B-00A0C93EC93B"
ROOT = "4F68BCE3-E8CD-4DB1-96E7-FBCAF984B709"
LUKS = "CA7D7CCB-63ED-4C53-861C-1742536059CC"
PASSWORD_HASH = "$y$j9T$abcdefgh$UGYCVcUwcoG0k8SZZ.Uz3i0RYQNy1YmYj4I4poBPer2"
USER_ID = os.getuid() or 1000
OWN_SOURCES = {"UUID=ad8885f6", "PARTUUID=04C5029f", "UUID=281C-D38C"}
SUBVOLUME_PATHS = ["@", "@home", "@log", "@pkg", "@/swap", "@/var/lib/machines", "@/var/lib/portables"]
FSTAB = """# Static information about the filesystems.

# /dev/nvme2n1p2
UUID=ad8885f6  /  btrfs  rw,relatime,compress=zstd:3,subvol=/@  0 0
UUID=ad8885f6  /home  btrfs  rw,subvol=/@home  0 0
/dev/disk/by-uuid/ad8885f6  /var/cache/pacman/pkg  btrfs  rw,subvol=/@pkg  0 0
PARTUUID=04c5029f  /var/log  btrfs  rw,subvol=/@log  0 0

# /dev/nvme2n1p1
#UUID=5678  /backup  ext4  noauto  0 0
UUID=281c-d38c  /boot  vfat  rw,fmask=0077,dmask=0077  0 2

#UUID=1234  /data  ext4  noauto  0 0
# the swap file
/swap/swapfile  none  swap  defaults  0 0
# games
UUID=547f  /home/bea/Disks/Data  btrfs  rw,subvol=/@games,nofail  0 0
UUID=0AAC  /home/bea/Disks/My\\040Trash  ntfs  nofail  0 0
tmpfs  /tmp  tmpfs  size=8G  0 0
"""
MOVED_MOUNTS = [
    MovedMount("/home/bea/Disks/Data", "/mnt/Data"),
    MovedMount("/home/bea/Disks/My Trash", "/mnt/My Trash"),
]
PRESET = """ALL_kver="/boot/vmlinuz-linux-cachyos"
PRESETS=('default')
#default_config="/etc/mkinitcpio.conf"
default_uki="/boot/EFI/Linux/arch-linux-cachyos.efi"
default_options="--splash /usr/share/systemd/bootctl/splash-arch.bmp"
fallback_uki="/boot/EFI/Linux/arch-linux-cachyos-fallback.efi"
"""
HOOKS = "base udev autodetect microcode modconf kms keyboard keymap consolefont block filesystems fsck"
NEW_HOOKS = (
    "base systemd keyboard autodetect microcode modconf kms sd-vconsole block sd-encrypt filesystems fsck"
)


def create_table(*partitions: tuple[str, int, int, str]) -> dict:
    return {
        "label": "gpt",
        "lastlba": 100 * GIB // 512 - 34,
        "sectorsize": 512,
        "partitions": [
            {
                "node": f"/dev/vda{number}",
                "start": start,
                "size": size,
                "type": kind,
                "uuid": f"AAAA-{number}",
                "name": name,
            }
            for number, (kind, start, size, name) in enumerate(partitions, 1)
        ],
    }


class LayoutTest(unittest.TestCase):
    ESP_PART = (ESP, 2048, 2097152, "EFI")
    ROOT_PART = (ROOT, 2099200, 100000000, "root")

    def find(self, *names: str, kinds: tuple[str, ...]) -> object:
        parts = [(LUKS, 102099200, 100000, name) for name in names]
        contents = {f"/dev/vda{number}": kind for number, kind in enumerate(kinds, 1)}
        return find_layout(create_table(self.ESP_PART, self.ROOT_PART, *parts), contents)

    def test_phases(self) -> None:
        cases = [
            ((), ("vfat", "btrfs"), Phase.UNTOUCHED),
            (("System (copying)",), ("vfat", "btrfs", "crypto_LUKS"), Phase.COPYING),
            (("System (copying)",), ("vfat", "btrfs", ""), Phase.COPYING),
            (("System (encrypting)",), ("vfat", "btrfs", "crypto_LUKS"), Phase.ENCRYPTING),
            (("System (encrypting)",), ("vfat", "", "crypto_LUKS"), Phase.ENCRYPTING),
            (("System (encrypting)",), ("vfat", "crypto_LUKS", "crypto_LUKS"), Phase.ENCRYPTING),
            (("System (finishing)",), ("vfat", "crypto_LUKS", "crypto_LUKS"), Phase.FINISHING),
        ]
        for names, kinds, phase in cases:
            with self.subTest(names=names, kinds=kinds):
                layout = self.find(*names, kinds=kinds)
                self.assertEqual(layout.phase, phase)
                self.assertEqual((layout.home_number, layout.system_number), (2, 3 if names else 0))
                self.assertEqual(layout.space_start + layout.space_sectors, 100 * GIB // 512 - 2048)

    def test_other_layouts_are_refused(self) -> None:
        cases = [
            ((), ("vfat", "ext4"), "ext4, not btrfs"),
            ((), ("ext4", "btrfs"), "not an EFI system partition"),
            (("Data",), ("vfat", "btrfs", "ntfs"), "3 partitions"),
            (("System",), ("vfat", "crypto_LUKS", "crypto_LUKS"), "encrypted already"),
            (("System (copying)",), ("vfat", "crypto_LUKS", "crypto_LUKS"), "not btrfs"),
        ]
        for names, kinds, reason in cases:
            with self.subTest(reason=reason), self.assertRaisesRegex(UnsupportedSystemError, reason):
                self.find(*names, kinds=kinds)


class RewriteTest(unittest.TestCase):
    def test_fstab(self) -> None:
        text, moved_mounts = rewrite_fstab(FSTAB, "NEW / btrfs", OWN_SOURCES, "/home/bea")
        self.assertEqual(moved_mounts, MOVED_MOUNTS)
        self.assertEqual(
            text,
            """NEW / btrfs
# Static information about the filesystems.

# /dev/nvme2n1p1
#UUID=5678  /backup  ext4  noauto  0 0

#UUID=1234  /data  ext4  noauto  0 0
# games
UUID=547f  /mnt/Data  btrfs  rw,subvol=/@games,nofail  0 0
UUID=0AAC  /mnt/My\\040Trash  ntfs  nofail  0 0
tmpfs  /tmp  tmpfs  size=8G  0 0
""",
        )

    def test_unknown_fstab_entries_are_refused(self) -> None:
        for entry in (
            "UUID=ad8885f6 /games btrfs subvol=/@games 0 0",
            "UUID=other /var/log ext4 defaults 0 0",
            "UUID=other none swap defaults 0 0",
            "UUID=other /home/bea ext4 defaults 0 0",
            "/home/bea/Music /srv/music none bind 0 0",
            "UUID=other /home/bea/Other/Data ext4 defaults 0 0",
            "UUID=other /home/bea/Disks/Data/inner ext4 defaults 0 0",
            "UUID=other /mnt ext4 defaults 0 0",
            "//nas/share /mnt/nas cifs credentials=/home/bea/.nas 0 0",
            "UUID=other",
        ):
            with self.subTest(entry=entry), self.assertRaises(UnsupportedSystemError):
                rewrite_fstab(f"{FSTAB}{entry}\n", "", OWN_SOURCES, "/home/bea")

    def test_command_line(self) -> None:
        old_text = (
            "# mine\nroot=PARTUUID=04c5029f zswap.enabled=1 rootflags=subvol=@ rw rootfstype=btrfs resume=/dev/vda3\n"
            'resume_offset=12 pcie_aspm.policy=performance my.option="a b"\n'
        )
        self.assertEqual(
            rewrite_command_line(old_text, "root=/dev/mapper/cryptroot rw"),
            'root=/dev/mapper/cryptroot rw zswap.enabled=1 pcie_aspm.policy=performance my.option="a b"\n',
        )

    def test_hooks(self) -> None:
        self.assertEqual(" ".join(replace_hooks(HOOKS.split())), NEW_HOOKS)
        self.assertNotIn("kms", replace_hooks(["base", "udev", "block", "filesystems"]))
        self.assertEqual(replace_hooks(NEW_HOOKS.split()), NEW_HOOKS.split())
        with self.assertRaisesRegex(UnsupportedSystemError, "lvm2"):
            replace_hooks([*HOOKS.split(), "lvm2"])

    def test_preset(self) -> None:
        expected_text = PRESET.replace('uki="/boot/', 'uki="/efi/')
        self.assertEqual(rewrite_preset(PRESET), expected_text)
        self.assertEqual(expected_text.count("/efi/"), 2)


class SubvolumeTest(unittest.TestCase):
    def check(self, *paths: str, has_leftovers: bool = False) -> None:
        listing = "\n".join(f"ID 256 gen 9 top level 5 path {path}" for path in paths)
        check_subvolumes(listing, "bea", has_leftovers)

    def test_subvolumes(self) -> None:
        self.check(*SUBVOLUME_PATHS)
        self.check(*SUBVOLUME_PATHS, "@home-bea", "@home-bea.partial", has_leftovers=True)
        for paths in (
            SUBVOLUME_PATHS[1:],
            [*SUBVOLUME_PATHS, "@home/bea/containers/a b"],
            [*SUBVOLUME_PATHS, "@/var/lib/machines/arch"],
            [*SUBVOLUME_PATHS, "@home-bea"],
        ):
            with self.subTest(paths=paths), self.assertRaises(UnsupportedSystemError):
                self.check(*paths)


class SizeTest(unittest.TestCase):
    def test_sizes(self) -> None:
        system = InstalledSystem(
            space_bytes=953 * GIB, used_bytes=667 * GIB, system_bytes=154 * GIB, swap_gib=64
        )
        self.assertEqual(system.choose_default_sizes(), (230, 64))
        self.assertEqual(system.find_system_range(64), range(224, 257))
        small_system = InstalledSystem(
            space_bytes=60 * GIB, used_bytes=40 * GIB, system_bytes=8 * GIB, swap_gib=4
        )
        self.assertEqual(small_system.choose_default_sizes(), (15, 1))


class PasswordTest(unittest.TestCase):
    def test_password(self) -> None:
        self.assertTrue(is_password_of(PASSWORD_HASH, "pw"))
        self.assertFalse(is_password_of(PASSWORD_HASH, "pw "))
        self.assertFalse(is_password_of("$y$broken", "pw"))


class EncryptionStateTest(unittest.TestCase):
    def test_states(self) -> None:
        plain_segment = {"type": "linear", "size": "1"}
        final_segment = {"type": "crypt", "size": "dynamic", "flags": ["backup-final"]}
        encrypted_segment = {"type": "crypt", "size": "1"}
        active_segment = {"type": "crypt", "size": "1", "flags": ["in-reencryption"]}
        for segments, is_required, state in (
            ([plain_segment, final_segment], True, "initialized"),
            ([plain_segment, encrypted_segment, final_segment], True, "running"),
            ([plain_segment, active_segment, final_segment], True, "running"),
            ([encrypted_segment], False, "done"),
        ):
            with self.subTest(state=state):
                configuration = {"requirements": {"mandatory": ["online-reencrypt-v2"]}} if is_required else {}
                metadata = {"config": configuration, "segments": dict(enumerate(segments))}
                self.assertEqual(find_encryption_state(metadata), state)


class FileTestCase(unittest.TestCase):
    def setUp(self) -> None:
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.directory = Path(directory.name)

    def write(self, path: str, text: str = "") -> Path:
        file = self.directory / path
        file.parent.mkdir(parents=True, exist_ok=True)
        if file.is_symlink():
            raise FileExistsError(f"{file} leads out of the test directory")
        file.write_text(text)
        return file

    def create_system(self) -> None:
        etc = "source/@/etc"
        self.write(f"{etc}/arch-release")
        self.write(f"{etc}/passwd", f"root:x:0:0::/root:/bin/bash\nbea:x:{USER_ID}:1000::/home/bea:/usr/bin/fish\n")
        self.write(f"{etc}/shadow", f"root:!*::::::\nbea:{PASSWORD_HASH}:20000::::::\n")
        self.write(f"{etc}/fstab", FSTAB)
        self.write(f"{etc}/kernel/cmdline", "root=PARTUUID=04c5029f rw mitigations=off\n")
        self.write(f"{etc}/mkinitcpio.conf", f"MODULES=(nvidia)\nHOOKS=(\n  {HOOKS}\n)\n")
        self.write(f"{etc}/mkinitcpio.d/linux-cachyos.preset", PRESET)
        self.write(f"{etc}/pam.d/greetd", GREETD_PAM)
        self.write(f"{etc}/pam.d/login", LOGIN_PAM)
        self.write(f"{etc}/pam.d/passwd", PASSWD_PAM)
        command = "Hyprland --config /usr/share/proscenio/greeter/hyprland.lua"
        self.write(f"{etc}/greetd/config.toml", f'[default_session]\ncommand = "{command}"\n')
        link = self.directory / etc / "systemd/system/display-manager.service"
        link.parent.mkdir(parents=True)
        link.symlink_to("/usr/lib/systemd/system/greetd.service")
        self.write("source/@/usr/lib/security/pam_proscenio_home.so")
        self.write("source/@/usr/lib/libtss2-esys.so.0")
        self.write("source/@/swap/swapfile", "\0" * 4086 + "SWAPSPACE2")
        (self.directory / "source/@home/bea/Disks/Data").mkdir(parents=True)
        os.chown(self.directory / "source/@home/bea", USER_ID, -1)


class InspectionTest(FileTestCase):
    def setUp(self) -> None:
        super().setUp()
        self.create_system()

    def inspect(self) -> InstalledSystem:
        listing = "\n".join(f"ID 256 gen 9 top level 5 path {path}" for path in SUBVOLUME_PATHS)
        sizes = (200 * GIB, 40 * GIB, 500 * GIB)
        return inspect_system(self.directory / "source", listing, OWN_SOURCES, False, *sizes)

    def test_supported_system(self) -> None:
        system = self.inspect()
        self.assertEqual(
            (system.user_name, system.password_hash, system.swap_gib, system.has_sbctl, system.reason),
            ("bea", PASSWORD_HASH, 1, False, ""),
        )
        account = Account("bea", USER_ID, 1000, PASSWORD_HASH)
        etc = self.directory / "source/@/etc"
        self.assertEqual(read_account(etc), account)
        with (etc / "passwd").open("a") as file:
            file.write("ann:x:1001:1001::/home/ann:/bin/sh\n")
        self.assertEqual(read_account(etc, "bea"), account)

    def test_unsupported_systems(self) -> None:
        etc = "source/@/etc"
        passwd = f"bea:x:{USER_ID}:1000::/home/bea:/bin/sh\n"
        display_manager = "/usr/lib/systemd/system/sddm.service"
        greetd = (self.directory / etc / "greetd/config.toml").read_text()
        cases = [
            (f"{etc}/passwd", f"{passwd}ann:x:1001:1001::/home/ann:/bin/sh\n", "2 users"),
            (f"{etc}/passwd", passwd.replace("/home/bea", "/srv/bea"), "/srv/bea"),
            (f"{etc}/shadow", "bea:!:20000::::::\n", "no password"),
            (f"{etc}/passwd", passwd.replace(str(USER_ID), str(USER_ID + 1)), "does not belong to bea"),
            ("source/@home/ann/file", "", "ann"),
            ("source/@home/bea/Disks/Data/file", "", "files of its own"),
            (f"{etc}/greetd/config.toml", "", "does not show the proscenio login screen"),
            (f"{etc}/greetd/config.toml", f"{greetd}[initial_session]\n", "initial_session"),
            (f"{etc}/mkinitcpio.d/linux.preset", PRESET, "2 presets"),
            (f"{etc}/mkinitcpio.d/linux-cachyos.preset", f'{PRESET}ALL_config="/etc/a"\n', "configuration of its own"),
            (
                f"{etc}/mkinitcpio.d/linux-cachyos.preset",
                PRESET.replace("--splash", "-c /etc/own.conf --splash"),
                "configuration of its own",
            ),
            (f"{etc}/mkinitcpio.d/linux-cachyos.preset", f'{PRESET}ALL_cmdline="/etc/b"\n', "sets the kernel command"),
            (
                f"{etc}/mkinitcpio.d/linux-cachyos.preset",
                PRESET.replace("('default')", "('default' 'fallback')") + 'fallback_options="--cmdline /etc/b"\n',
                "sets the kernel command line",
            ),
            (f"{etc}/mkinitcpio.d/linux-cachyos.preset", PRESET.replace("default_uki", "#"), "unified kernel image"),
            (f"{etc}/mkinitcpio.conf.d/own.conf", "HOOKS+=(encrypt)\n", "hook encrypt"),
            (f"{etc}/cmdline.d/root.conf", "root=/dev/vda2\n", "root.conf"),
            (f"{etc}/kernel/cmdline", "root=/dev/vda2 rd.luks.name=1=data\n", "another encrypted disk"),
            ("source/@/mnt/Data/file", "", "/mnt/Data is in use"),
            (f"{etc}/systemd/system/home-bea-Games.mount", "", "home-bea-Games.mount"),
            ("source/@/usr/share/secureboot/keys/PK/PK.pem", "", "sbctl setup --migrate"),
            (f"{etc}/crypttab", "data UUID=1 /home/bea/key\n", "/etc/crypttab"),
            ("source/@/swap/swapfile", "\0" * 4086 + "S1SUSPEND\0", "hibernated"),
            (f"{etc}/systemd/system/display-manager.service", display_manager, "login screen"),
            ("source/@/usr/lib/security/pam_proscenio_home.so", None, "pam_proscenio_home.so is missing. Install"),
            ("source/@/usr/lib/libtss2-esys.so.0", None, "tpm2-tss"),
        ]
        for path, text, reason in cases:
            with self.subTest(reason=reason):
                self.setUp()
                file = self.directory / path
                if text is None or file.is_symlink():
                    file.unlink()
                if text is not None and path.endswith(".service"):
                    file.symlink_to(text)
                elif text is not None:
                    self.write(path, text)
                with self.assertRaisesRegex(UnsupportedSystemError, reason):
                    self.inspect()


class HomeTest(FileTestCase):
    def test_home_moves_to_the_root_of_the_subvolume(self) -> None:
        self.write("old/bea/.bashrc", "a")
        self.write("old/bea/bea/file", "b")
        (self.directory / "old/bea/hard link").hardlink_to(self.directory / "old/bea/.bashrc")
        (self.directory / "old/bea/broken").symlink_to("nowhere")
        for name in ("Data", "My Trash"):
            (self.directory / "old/bea/Disks" / name).mkdir(parents=True)
        (self.directory / "old/bea").chmod(0o700)
        os.setxattr(self.directory / "old/bea", "user.test", b"value")
        subprocess.run(["cp", "-a", self.directory / "old", self.directory / "new"], check=True)
        old_home, new_home = self.directory / "old/bea", self.directory / "new"

        move_home_to_root(new_home, "bea")
        self.assertEqual(list(find_differences(old_home, new_home, set())), [])
        self.assertEqual(os.getxattr(new_home, "user.test"), b"value")
        self.assertTrue((new_home / "hard link").samefile(new_home / ".bashrc"))

        link_moved_mounts(new_home, "/home/bea", MOVED_MOUNTS)
        self.assertEqual((new_home / "Disks/My Trash").readlink(), Path("/mnt/My Trash"))
        moved_paths = {"Disks/Data", "Disks/My Trash"}
        self.assertEqual(list(find_differences(old_home, new_home, moved_paths)), [])

        (new_home / "bea/file").write_text("changed")
        (new_home / "broken").unlink()
        new_home.chmod(0o755)
        self.assertEqual(sorted(find_differences(old_home, new_home, moved_paths)), [".", "bea/file", "broken"])

    def test_no_cow_attribute_is_kept(self) -> None:
        with tempfile.TemporaryDirectory(dir=DIRECTORY) as name:
            source, target = Path(name, "source"), Path(name, "target")
            (source / "images").mkdir(parents=True)
            target.mkdir()
            (source / "single").touch()
            paths = [source / "images", source / "single"]
            if subprocess.run(["chattr", "+C", *paths], capture_output=True, check=False).returncode:
                self.skipTest("the file system has no No_COW attribute")
            for file in ("images/disk", "single", "other"):
                (source / file).write_text("data")
            (source / "images").chmod(0o711)
            result = run_bash('copy_files "$1" "$2"', str(source), str(target))
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual((target / "images").stat().st_mode & 0o777, 0o711)
            self.assertEqual((target / "single").read_text(), "data")
            flags = [is_no_cow(target / file) for file in ("images", "images/disk", "single", "other")]
            self.assertEqual(flags, [True, True, True, False])
            create_no_cow_entries(source, target)


class ProtectionTest(FileTestCase):
    IMMUTABLE = 0x10

    def setUp(self) -> None:
        super().setUp()
        self.flags = {}
        for name, function in (
            ("read_inode_flags", lambda path: self.flags.get(path.relative_to(self.directory).as_posix(), 0)),
            ("add_inode_flags", self.add_flags),
        ):
            patcher = patch(f"conversion.{name}", function)
            patcher.start()
            self.addCleanup(patcher.stop)

    def add_flags(self, path: Path, flags: int) -> None:
        self.flags[path.relative_to(self.directory).as_posix()] = flags

    def test_protection_is_copied(self) -> None:
        for path in ("source/etc/resolv.conf", "source/etc/other", "source/gone", "target/etc/resolv.conf"):
            self.write(path)
        (self.directory / "source/etc/link").symlink_to("/nowhere")
        self.flags = {"source/etc/resolv.conf": self.IMMUTABLE | 1, "source/gone": self.IMMUTABLE}
        copy_protection(self.directory / "source", self.directory / "target")
        self.assertEqual(
            {path: flags for path, flags in self.flags.items() if path.startswith("target")},
            {"target/etc/resolv.conf": self.IMMUTABLE},
        )

    def test_protected_entries_that_would_move_are_refused(self) -> None:
        self.write("@home/bea/.bashrc")
        self.write("@home/bea/Music/song")
        (self.directory / "@home/bea/Disks/Data").mkdir(parents=True)
        (self.directory / "@home/bea/link").symlink_to("/nowhere")
        mounts = [MovedMount("/home/bea/Disks/Data", "/mnt/Data")]
        account = Account("bea", os.getuid(), 1000, PASSWORD_HASH)
        for path, is_refused in (("Music/song", False), ("", True), (".bashrc", True), ("Disks/Data", True)):
            with self.subTest(path=path):
                self.flags = {f"@home/bea/{path}".rstrip("/"): self.IMMUTABLE}
                if is_refused:
                    with self.assertRaisesRegex(UnsupportedSystemError, "chattr"):
                        check_home_directory(self.directory / "@home", account, mounts)
                else:
                    check_home_directory(self.directory / "@home", account, mounts)


class CopyTest(FileTestCase):
    SCRIPT = """
sync() { :; }
sysctl() { :; }
SOURCE=$1/source
TARGET=$1/target
compare_copy
"""

    def test_a_changed_byte_is_found(self) -> None:
        for path in ("@/etc/file", "@/efi/hidden", "@log/log", "@pkg/package"):
            self.write(f"source/{path}", "data")
        target = self.directory / "target"
        shutil.copytree(self.directory / "source/@", target)
        shutil.copytree(self.directory / "source/@log", target / "var/log")
        shutil.copytree(self.directory / "source/@pkg", target / "var/cache/pacman/pkg")
        self.assertEqual(run_bash(self.SCRIPT, str(self.directory)).returncode, 0)

        file = target / "var/log/log"
        status = file.stat()
        file.write_text("dato")
        os.utime(file, ns=(status.st_atime_ns, status.st_mtime_ns))
        result = run_bash(self.SCRIPT, str(self.directory))
        self.assertEqual(result.returncode, 1)
        self.assertIn("The copy differs from the original", result.stderr)

        (self.directory / "source/@log").rename(self.directory / "source/lost")
        self.assertIn("could not be compared", run_bash(self.SCRIPT, str(self.directory)).stderr)


class PartitionTest(FileTestCase):
    SCRIPT = """
DISK=$1
HOME_SUBVOLUME=@home-bea
SOURCE=$2
read_sector_size() { echo 512; }
lsblk() { sfdisk --dump "$DISK" | awk '/ : start=/ { print $1, "part" }'; }
blkid() { case ${*: -1} in *1) echo vfat ;; *2) echo btrfs ;; esac; }
mount() { :; }
umount() { :; }
udevadm() { :; }
wait_for_partitions() { :; }
blockdev() { sfdisk --json "$DISK" | python3 -c 'import json, sys
print(json.load(sys.stdin)["partitiontable"]["partitions"][1]["size"] * 512)'; }
btrfs() {
  local partition_bytes
  case $1 in
    filesystem)
      partition_bytes=$(blockdev)
      [[ $3 == 2:* ]] || { echo "cannot find that device"; return 1; }
      ((${3#2:} <= partition_bytes)) || { echo "larger than the partition"; return 1; }
      echo "${3#2:}" >"$SOURCE/size"
      ;;
    inspect-internal)
      echo "dev_item.devid 2"
      if [[ -e $SOURCE/size ]]; then
        echo "dev_item.total_bytes $(<"$SOURCE/size")"
      fi
      ;;
  esac
}
for SYSTEM_GIB in 2 1 3; do
  read_disk_layout
  make_room >&2
  sfdisk --json "$DISK"
done
read_file_system_bytes() { echo 5; }
read_disk_layout
SYSTEM_GIB=1
make_room
"""

    def test_room_can_be_made_again_with_another_size(self) -> None:
        disk = self.directory / "disk.img"
        with disk.open("wb") as file:
            file.truncate(8 * GIB)
        table = f'label: gpt\nsize=1GiB, type={ESP}, name="EFI"\ntype={ROOT}, name="root"\n'
        subprocess.run(["sfdisk", "--quiet", str(disk)], input=table, text=True, check=True)
        result = run_bash(self.SCRIPT, str(disk), str(self.directory))
        self.assertEqual(result.returncode, 1)
        self.assertIn("the partition stays as it is", result.stderr)
        decoder = json.JSONDecoder()
        text = result.stdout
        tables = []
        for _ in range(3):
            parsed_table, end = decoder.raw_decode(text.lstrip())
            tables.append(parsed_table["partitiontable"]["partitions"])
            text = text.lstrip()[end:]
        self.assertEqual(len({(esp["uuid"], home["uuid"], home["start"]) for esp, home, _ in tables}), 1, result.stderr)
        for (_, home, system), system_gib in zip(tables, (2, 1, 3), strict=True):
            with self.subTest(system_gib=system_gib):
                self.assertEqual(system["name"], "System (copying)")
                self.assertEqual(home["start"] + home["size"], system["start"])
                self.assertEqual((system["start"] + system["size"]) * 512, 8 * GIB - MIB)
                self.assertTrue(0 <= system["size"] * 512 - system_gib * GIB < MIB)


class IdentifierTest(unittest.TestCase):
    SCRIPT = """
HOME_PARTITION=home ESP_UUID=esp-1 HOME_UUID=HOME-1 SYSTEM_UUID=-
blkid() { echo btrfs-1; }
lsblk() { printf '%s\\n' ' ' 'esp-1 AAAA' 'home-1 btrfs-1' ' other' "$CLONE"; }
CLONE=$1
require_unique_identifiers
"""

    def test_a_copy_of_the_disk_is_refused(self) -> None:
        for clone, status in (("x-1 y-1", 0), ("home-1 z", 1), ("esp-1 z", 1), ("x-1 btrfs-1", 1)):
            with self.subTest(clone=clone):
                result = run_bash(self.SCRIPT, clone)
                self.assertEqual(result.returncode, status, result.stderr)
                self.assertEqual("Detach a copy" in result.stderr, bool(status))


class PlatformKeyTest(FileTestCase):
    def test_enrolled_keys_are_found(self) -> None:
        certificate = os.urandom(300)
        self.write("var/lib/sbctl/keys/PK/PK.pem", ssl.DER_cert_to_PEM_cert(certificate))
        variable = self.directory / "PK-guid"
        script = 'TARGET=$1 EFI_VARIABLES=$1; if has_enrolled_keys; then echo yes; else echo no; fi'
        for content, output in ((None, "no\n"), (b"other", "no\n"), (b"head" + certificate, "yes\n")):
            with self.subTest(output=output):
                if content is not None:
                    variable.write_bytes(content)
                self.assertEqual(run_bash(script, str(self.directory)).stdout, output)


class DiskCheckTest(unittest.TestCase):
    SCRIPT = """
mount_source() { :; }
umount() { :; }
HOME_PARTITION=home
btrfs() { return "$SCRUB_STATUS"; }
dd() { echo "$*"; return "$READ_STATUS"; }
SCRUB_STATUS=$1 READ_STATUS=$2
scrub_old_system
"""

    def test_unreadable_blocks_stop_the_conversion(self) -> None:
        for scrub_status, read_status, reason in (
            (3, 0, "do not match their checksum"),
            (1, 0, "did not finish"),
            (0, 1, "cannot be read"),
            (0, 0, ""),
        ):
            with self.subTest(reason=reason):
                result = run_bash(self.SCRIPT, str(scrub_status), str(read_status))
                self.assertEqual(result.returncode, int(bool(reason)))
                self.assertIn(reason, result.stderr)


class HibernationTest(FileTestCase):
    def test_hibernated_system_is_refused_in_every_phase(self) -> None:
        self.write("HibernateLocation-8cf2644b-4b0b-428f-9387-6d876050dc67")
        script = "EFI_VARIABLES=$1; find_disk_layout() { echo finishing; }; read_disk_layout"
        result = run_bash(script, str(self.directory))
        self.assertEqual(result.returncode, 1)
        self.assertIn("is hibernated", result.stderr)


class OldKernelTest(FileTestCase):
    def test_only_kernels_move_from_the_boot_partition(self) -> None:
        for name in ("vmlinuz-linux", "initramfs-linux.img", "amd-ucode.img", "shellx64.efi", "memtest86+/memtest.efi"):
            self.write(f"target/efi/{name}", name)
        (self.directory / "target/boot").mkdir()
        script = "TARGET=$1/target ESP_MOUNT=$1/target/efi; copy_old_kernel; remove_old_kernel"
        result = run_bash(script, str(self.directory))
        self.assertEqual(result.returncode, 0, result.stderr)
        kernel_files = {"vmlinuz-linux", "initramfs-linux.img", "amd-ucode.img"}
        self.assertEqual({path.name for path in (self.directory / "target/boot").iterdir()}, kernel_files)
        remaining_names = {path.name for path in (self.directory / "target/efi").iterdir()}
        self.assertEqual(remaining_names, {"shellx64.efi", "memtest86+"})


class HomeCheckTest(FileTestCase):
    SCRIPT = """
TARGET=$1 HOME_SUBVOLUME=@home-bea PHASE=encrypting HOME_MAPPING=home-bea HOME_PARTITION=home
WORK_DIRECTORY=$1
mkdir -p "$TARGET$STATE_DIRECTORY"
echo stale >"$TARGET$DAMAGE_REPORT"
enroll_home_keys() { :; }
has_usable_tpm() { :; }
open_with_password() { :; }
mount_source() { :; }
umount() { :; }
sync() { :; }
journalctl() { :; }
btrfs() { return "$SCRUB_STATUS"; }
compare_homes() { echo "differs: $COMPARISON_STATUS" >&2; return "$COMPARISON_STATUS"; }
configure_home() { :; }
set_phase() { echo "$1"; }
require_file() { :; }
require_home_owner() { :; }
findmnt() { echo noauto; }
mount() { [[ $3 != noauto ]] || ((SCRUB_STATUS == 0)); }
sfdisk() { :; }
remove_old_kernel() { :; }
copy_old_protection() { :; }
release_source() { :; }
remove_old_subvolumes() { echo removed; }
SCRUB_STATUS=$2 COMPARISON_STATUS=$3
KERNEL_IMAGE=kernel HOME_DIRECTORY=$1/home USER_NAME=bea DISK=disk HOME_NUMBER=2 SYSTEM_NUMBER=3
check_home
remove_old_system
echo "${#NOTES[@]}"
"""

    def test_old_system_stays_beside_a_damaged_home(self) -> None:
        for scrub_status, comparison_status, output in (
            (0, 0, "finishing\nremoved\n0\n"),
            (3, 0, "finishing\nThe home partition could not be read without errors:\n1\n"),
            (1, 0, "finishing\nThe home partition could not be read without errors:\n1\n"),
            (0, 1, "finishing\ndiffers: 1\n1\n"),
        ):
            with self.subTest(scrub_status=scrub_status, comparison_status=comparison_status):
                result = run_bash(self.SCRIPT, str(self.directory), str(scrub_status), str(comparison_status))
                self.assertEqual((result.returncode, result.stdout), (0, output), result.stderr)
                self.assertFalse((self.directory / "var/lib/install-arch").exists())


class InterruptTest(unittest.TestCase):
    SCRIPT = """
LOG=/dev/null
check_answers() { STEPS=("First:first" "Second:second"); }
first() { bash -c 'trap "exit 0" INT; kill -INT "$PPID"; kill -INT "$$"'; }
second() { echo second ran; }
finish() { echo "stopped: $STEP" >&"$ORIGINAL_STDOUT"; }
install_system /dev/null
"""

    def test_an_interrupt_ends_the_step_whose_program_ends_normally(self) -> None:
        output = run_bash(self.SCRIPT).stdout
        self.assertIn("stopped: First", output)
        self.assertNotIn("second ran", output)


class NewImageTest(FileTestCase):
    SCRIPT = """
TARGET=$1 SYSTEM_PARTITION=system
cryptsetup() { echo uuid-1; }
run_in_target() { cat "$TARGET$2.list"; }
require_image_options
"""

    def test_every_image_can_open_the_system(self) -> None:
        options, hook = "rd.luks.name=uuid-1=cryptroot", "usr/lib/systemd/systemd-cryptsetup"
        for fallback_options, fallback_files, status in (
            (options, hook, 0),
            ("root=UUID=1", hook, 1),
            (options, "usr/bin/udevadm", 1),
        ):
            with self.subTest(fallback_options=fallback_options, fallback_files=fallback_files):
                self.write("efi/EFI/Linux/arch.efi", options)
                self.write("efi/EFI/Linux/arch.efi.list", hook)
                self.write("efi/EFI/Linux/fallback.efi", fallback_options)
                self.write("efi/EFI/Linux/fallback.efi.list", fallback_files)
                self.assertEqual(run_bash(self.SCRIPT, str(self.directory)).returncode, status)


class OldImageTest(FileTestCase):
    SCRIPT = """
SOURCE=$1 ESP_MOUNT=$1/esp PHASE=$2 ESP_PARTITION=esp HOME_PARTITION=home HOME_UUID=part-1
find_kernel_image() { KERNEL_IMAGE=/efi/EFI/Linux/arch.efi; }
blkid() { echo fs-1; }
mount() { :; }
umount() { :; }
check_old_image
"""

    def test_the_old_image_has_to_name_its_partition(self) -> None:
        for text, phase, status, can_start in (
            ("root=UUID=FS-1", "untouched", 0, "true"),
            ("root=PARTUUID=part-1", "untouched", 0, "true"),
            ("root=LABEL=arch", "untouched", 1, "true"),
            (None, "untouched", 1, "false"),
            (None, "copying", 0, "false"),
        ):
            with self.subTest(text=text, phase=phase):
                image = self.write("esp/EFI/Linux/arch.efi", text or "")
                if text is None:
                    image.unlink()
                result = run_bash(self.SCRIPT, str(self.directory), phase)
                self.assertEqual((result.returncode, result.stdout), (status, f"{can_start}\n"))

    def test_an_image_that_the_installer_deleted_is_not_missed(self) -> None:
        (self.directory / "esp/EFI/Linux").mkdir(parents=True)
        self.write("esp/EFI/Linux/arch.efi", "root=UUID=FS-1")
        script = self.SCRIPT.replace("check_old_image", "remove_old_boot_files; check_old_image")
        result = run_bash(script, str(self.directory), "untouched")
        self.assertEqual((result.returncode, result.stdout), (0, "false\n"), result.stderr)


class HomeEncryptionTest(FileTestCase):
    SCRIPT = """
HOME_PARTITION=$1/home.img
TARGET=$1/target
mkdir -p "$TARGET$STATE_DIRECTORY"
WORK_DIRECTORY=$1
KEY_FILE=$1/key
RECOVERY_KEY=$2
PHASE=encrypting
sync() { :; }
blockdev() { :; }
cryptsetup() {
  local arguments=("$@")
  if [[ $1 == reencrypt ]]; then
    echo "$*" >>"$WORK_DIRECTORY/commands"
    if [[ $2 == --encrypt ]]; then
      arguments=("${arguments[@]/argon2id/pbkdf2}" --pbkdf-force-iterations 1000)
    else
      arguments+=(--force-offline-reencrypt)
    fi
  fi
  unshare --map-root-user --mount bash -c 'mount -t tmpfs tmpfs /run && exec cryptsetup "$@"' bash "${arguments[@]}"
}
"""

    def setUp(self) -> None:
        super().setUp()
        command = ["unshare", "--map-root-user", "--mount", "mount", "-t", "tmpfs", "tmpfs", "/run"]
        if subprocess.run(command, capture_output=True, check=False).returncode:
            self.skipTest("needs user namespaces")
        self.image = self.directory / "home.img"
        self.data = os.urandom(40 * MIB)
        with self.image.open("wb") as file:
            file.write(self.data)
            file.truncate(128 * MIB)

    def run_steps(self, steps: str) -> subprocess.CompletedProcess:
        return run_bash(self.SCRIPT + steps, str(self.directory), RECOVERY_KEY)

    def count_commands(self, option: str) -> int:
        return (self.directory / "commands").read_text().count(option)

    def test_interrupted_start_begins_anew(self) -> None:
        result = self.run_steps(
            """
save_home_head
write_key_file
initialize_home_encryption
dd if=/dev/urandom of="$HOME_PARTITION" bs=1M count=3 conv=notrunc
initialize_home_encryption
read_encryption_state
"""
        )
        self.assertEqual((result.returncode, result.stdout), (0, "initialized\n"), result.stderr)
        with self.image.open("rb") as file:
            file.seek(16 * MIB)
            self.assertEqual(file.read(24 * MIB), self.data[16 * MIB :])
            file.seek(112 * MIB)
            self.assertEqual(file.read(16 * MIB), self.data[: 16 * MIB])

    def test_encryption_goes_on_and_ends_once(self) -> None:
        result = self.run_steps("save_home_head; encrypt_home; encrypt_home; read_encryption_state")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stdout.splitlines()[-1], "done")
        self.assertEqual((self.count_commands("--init-only"), self.count_commands("--resume-only")), (1, 1))

    def test_old_system_that_ran_again_is_left_alone(self) -> None:
        superblock = 64 * 1024 + 64
        with self.image.open("r+b") as file:
            file.seek(superblock)
            file.write(b"_BHRfS_M" + (7).to_bytes(8, "little"))
        steps = """
save_home_head
set_phase() { echo "phase $1"; }
printf '\\x08' | dd of="$HOME_PARTITION" bs=1 seek=$((64 * 1024 + 72)) conv=notrunc
cp "$HOME_PARTITION" "$1/before"
trap 'cmp "$HOME_PARTITION" "$WORK_DIRECTORY/before" && echo untouched' EXIT
encrypt_home
"""
        result = self.run_steps(steps)
        self.assertEqual(result.returncode, 1)
        self.assertEqual(result.stdout.splitlines()[-2:], ["phase copying", "untouched"], result.stderr)
        self.assertIn("begins anew", result.stderr)

    def test_an_image_that_outlived_the_encryption_is_not_written_back(self) -> None:
        result = self.run_steps(
            'save_home_head; cp "$TARGET$HEAD_IMAGE" "$1/image"; encrypt_home; cp "$1/image" "$TARGET$HEAD_IMAGE"\n'
            'cp "$HOME_PARTITION" "$1/before"; encrypt_home; cmp "$HOME_PARTITION" "$1/before"'
        )
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertFalse((self.directory / "target/var/lib/install-arch/home-head.img").exists())

    def test_a_home_without_header_and_image_is_left_alone(self) -> None:
        result = self.run_steps("encrypt_home")
        self.assertEqual(result.returncode, 1)
        self.assertIn("left alone", result.stderr)
        with self.image.open("rb") as file:
            self.assertEqual(file.read(40 * MIB), self.data)


class ResumptionTest(FileTestCase):
    SCRIPT = """
RECOVERY_KEY=$1
claim_computer() { :; }
SYSTEM_PARTITION=system
cryptsetup() { echo "$* $(cat)"; }
mount_subvolumes() { exit; }
open_with_tpm() { return STATUS; }
open_converted_system
"""

    def test_recovery_key_opens_the_system_when_the_tpm_refuses(self) -> None:
        for status, output in ((0, ""), (1, f"open --key-file=- system cryptroot {RECOVERY_KEY}\n")):
            with self.subTest(status=status):
                result = run_bash(self.SCRIPT.replace("STATUS", str(status)), RECOVERY_KEY)
                self.assertEqual(result.stdout, output, result.stderr)


class ConversionDryRunTest(FileTestCase):
    ANSWERS = {
        "DISK_SPACE": "installed",
        "SYSTEM_GIB": "100",
        "SWAP_GIB": "4",
        "USER_PASSWORD": "top-secret-password",
        "RECOVERY_KEY": RECOVERY_KEY,
    }

    def setUp(self) -> None:
        super().setUp()
        self.create_system()

    def run_conversion(self, phase: str, secure_boot: str) -> subprocess.CompletedProcess:
        disk = next(path.name for path in Path("/sys/block").iterdir() if (path / "device").exists())
        values = {**self.ANSWERS, "DISK": disk, "SECURE_BOOT": secure_boot}
        answers = self.write("answers", "".join(f"{name}={value}\n" for name, value in values.items()))
        system = InstalledSystem(
            user_name="bea",
            password_hash=PASSWORD_HASH,
            space_bytes=500 * GIB,
            used_bytes=200 * GIB,
            system_bytes=40 * GIB,
            has_sbctl=True,
        )
        script = f"""
source "{DIRECTORY}/dry-run.sh"
SYSTEM_ROOT=$2
find_disks() {{ echo {disk}; }}
find_disk_layout() {{ echo {phase} esp-uuid 04c5029f 2 1046478848 system-uuid 3 2099200 1046478848; }}
inspect_installed_system() {{ echo '{json.dumps(vars(system))}'; }}
has_usable_tpm() {{ :; }}
install_system "$1"
"""
        return run_bash(script, str(answers), str(self.directory / "source/@"))

    @unittest.skipUnless(
        any((path / "device").exists() for path in Path("/sys/block").iterdir()), "needs a disk to name"
    )
    def test_prints_every_step_and_no_secret(self) -> None:
        for phase, steps, secure_boot in (
            ("untouched", "CONVERSION_STEPS", "yes"),
            ("finishing", "RESUMPTION_STEPS", "no"),
        ):
            with self.subTest(phase=phase):
                if phase == "finishing":
                    entries = "/dev/mapper/home-bea /home/bea btrfs noauto,subvol=/@home-bea 0 0\n"
                    entries += "/dev/mapper/home-data /data btrfs defaults 0 0\n"
                    self.write("source/@/etc/fstab", entries)
                    self.write("source/@/etc/mkinitcpio.d/a-second.preset", "PRESETS=('default')\n")
                titles = run_bash(f'printf "%s\\n" "${{{steps}[@]%:*}}"').stdout.splitlines()
                result = self.run_conversion(phase, secure_boot)
                output = result.stdout + result.stderr
                self.assertEqual(result.returncode, 0, output)
                printed_titles = [line[4:] for line in result.stdout.splitlines() if line.startswith("==> ")]
                self.assertEqual(
                    printed_titles, ["Reading the answers", *titles, "Files the installer writes", "Finished"]
                )
                self.assertNotIn("top-secret-password", output)
                self.assertNotIn(RECOVERY_KEY, output)
                self.assertNotIn("command not found", output)
                self.assertNotIn("ufw.conf", output)
                if phase == "untouched":
                    self.assertIn(f"HOOKS=({NEW_HOOKS})", output)
                    self.assertIn("rootflags=subvol=/@ rw mitigations=off", output)
                    self.assertIn("UUID=547f  /mnt/Data", output)
                    self.assertIn("rm /run/install-arch/source/@/swap/swapfile", output)
                    for subvolume in ("@", "@home", "@log", "@pkg"):
                        self.assertRegex(output, rf"subvolume delete .*/source/{subvolume}\n")
                    self.assertLess(output.index("System\\ \\(encrypting\\)"), output.index("--init-only"))
                    self.assertLess(
                        output.index("scrub", output.index("--resume-only")),
                        output.index("subvolume delete --recursive"),
                    )

    def test_every_step_says_what_an_interruption_does(self) -> None:
        result = run_bash('list_interruptions "${CONVERSION_STEPS[@]}" "${RESUMPTION_STEPS[@]}"')
        self.assertEqual(result.returncode, 0, result.stderr)
        for line in result.stdout.splitlines():
            self.assertRegex(line, r"^[^\t]+\t.+$")

    def test_steps_after_the_old_system_stopped_starting(self) -> None:
        output = run_bash("main --list-stranded-steps").stdout
        self.assertEqual(output.count("does not start any more"), 8)
        self.assertNotIn("harmless: the old system", output)

    def test_an_installation_says_nothing_of_interruptions(self) -> None:
        result = run_bash("main --list-steps")
        self.assertIn("Setting up Secure Boot\n", result.stdout, result.stderr)
        self.assertNotIn("\t", result.stdout)


if __name__ == "__main__":
    unittest.main()
