import ctypes
import fcntl
import json
import os
import re
import shutil
import stat
import subprocess
import sys
from collections.abc import Iterator
from dataclasses import asdict, dataclass, replace
from enum import Enum
from itertools import islice
from pathlib import Path

from answers import GIB, MIB, InstalledSystem

ESP_TYPE = "c12a7328-f81f-11d2-ba4b-00a0c93ec93b"
SUBVOLUMES = {"@", "@home", "@log", "@pkg"}
NESTED_SUBVOLUMES = {"@/swap", "@/var/lib/machines", "@/var/lib/portables"}
SYSTEM_MOUNT_POINTS = {"/", "/home", "/boot", "/efi", "/swap", "/var/log", "/var/cache/pacman/pkg"}
SWAP_FILE = "/swap/swapfile"
SWAP_SIGNATURE_OFFSET = 4086
SWAP_SIGNATURE = b"SWAPSPACE2"
ROOT_OPTIONS = {"root", "rootflags", "rootfstype", "resume", "resume_offset", "cryptdevice", "cryptkey", "ro", "rw"}
HOOKS = (
    "base systemd plymouth keyboard autodetect microcode modconf kms sd-vconsole block sd-encrypt filesystems fsck"
).split()
REQUIRED_HOOKS = {"base", "systemd", "keyboard", "sd-vconsole", "block", "sd-encrypt", "filesystems"}
REPLACED_HOOKS = {"udev", "keymap", "consolefont", "usr", "resume"}
HOME_MODULE = "usr/lib/security/pam_proscenio_home.so"
GREETER_FILES = "/usr/share/proscenio/greeter/"
MOVED_MOUNT_DIRECTORY = "/mnt"
MOVED_HOME = ".install-arch-home"
SHOWN_DIFFERENCE_COUNT = 20
FS_IOC_GETFLAGS = 0x80086601
FS_IOC_SETFLAGS = 0x40086602
FS_NOCOW_FL = 0x00800000
FS_PROTECTION_FL = 0x00000010 | 0x00000020
NOBODY_ID = 65534


class UnsupportedSystemError(Exception):
    pass


class Phase(Enum):
    UNTOUCHED = ""
    COPYING = "System (copying)"
    ENCRYPTING = "System (encrypting)"
    FINISHING = "System (finishing)"


@dataclass(frozen=True)
class Layout:
    phase: Phase
    esp_uuid: str
    home_uuid: str
    home_number: int
    home_sectors: int
    system_uuid: str
    system_number: int
    space_start: int
    space_sectors: int


@dataclass(frozen=True)
class MovedMount:
    old_path: str
    new_path: str


@dataclass(frozen=True)
class Account:
    name: str
    uid: int
    gid: int
    password_hash: str


def find_layout(table: dict, contents: dict[str, str]) -> Layout:
    if table["label"] != "gpt":
        raise UnsupportedSystemError("The disk has no GPT partition table.")
    partitions = sorted(table.get("partitions", []), key=lambda partition: partition["start"])
    kinds = [contents.get(partition["node"], "") for partition in partitions]
    phase = Phase.UNTOUCHED
    if len(partitions) == 3:
        name = partitions[2].get("name", "")
        if name == "System" and kinds[1:] == ["crypto_LUKS", "crypto_LUKS"]:
            raise UnsupportedSystemError("The system on this disk is encrypted already.")
        phase = next((phase for phase in Phase if phase.value and phase.value == name), Phase.UNTOUCHED)
    if len(partitions) != (2 if phase is Phase.UNTOUCHED else 3):
        raise UnsupportedSystemError(
            f"The disk has {len(partitions)} partitions. Only one with an EFI system partition and a btrfs "
            "partition, and nothing else, can be converted."
        )
    esp, home = partitions[:2]
    if esp["type"].lower() != ESP_TYPE or kinds[0] != "vfat":
        raise UnsupportedSystemError("The first partition is not an EFI system partition.")
    if phase in (Phase.UNTOUCHED, Phase.COPYING) and kinds[1] != "btrfs":
        raise UnsupportedSystemError(f"The second partition has {kinds[1] or 'nothing known'}, not btrfs.")
    alignment = MIB // table["sectorsize"]
    space_end = (table["lastlba"] + 1) // alignment * alignment
    return Layout(
        phase=phase,
        esp_uuid=esp["uuid"].lower(),
        home_uuid=home["uuid"].lower(),
        home_number=read_partition_number(home["node"]),
        home_sectors=home["size"],
        system_uuid=partitions[2]["uuid"].lower() if phase is not Phase.UNTOUCHED else "-",
        system_number=read_partition_number(partitions[2]["node"]) if phase is not Phase.UNTOUCHED else 0,
        space_start=home["start"],
        space_sectors=space_end - home["start"],
    )


def read_partition_number(node: str) -> int:
    return int(re.search(r"\d+$", node)[0])


def check_subvolumes(listing: str, user_name: str, has_leftovers: bool) -> None:
    paths = {line.split(" path ", 1)[1] for line in listing.splitlines()}
    missing_paths = sorted(SUBVOLUMES - paths)
    if missing_paths:
        raise UnsupportedSystemError(f"The btrfs partition has no subvolume {missing_paths[0]}.")
    known_paths = SUBVOLUMES | NESTED_SUBVOLUMES
    if has_leftovers:
        known_paths |= {f"@home-{user_name}", f"@home-{user_name}.partial"}
    other_paths = sorted(paths - known_paths)
    if other_paths:
        raise UnsupportedSystemError(
            f"The btrfs partition has the subvolume {other_paths[0]}, which the conversion would lose. "
            "Delete it or move its files into a folder first."
        )


def read_account(etc: Path, user_name: str = "") -> Account:
    accounts = [line.split(":") for line in (etc / "passwd").read_text().splitlines() if line]
    users = [account for account in accounts if 1000 <= int(account[2]) < 60000]
    if user_name:
        users = [account for account in users if account[0] == user_name]
    if len(users) != 1:
        raise UnsupportedSystemError(f"The system has {len(users)} users, only one is supported.")
    name, _, uid, gid, _, home, _ = users[0]
    if home.rstrip("/") != f"/home/{name}":
        raise UnsupportedSystemError(f"The home of {name} is {home}, not /home/{name}.")
    hashes = dict(line.split(":")[:2] for line in (etc / "shadow").read_text().splitlines() if line)
    password_hash = hashes.get(name, "")
    if not password_hash.startswith("$"):
        raise UnsupportedSystemError(f"{name} has no password to log in with. Set one with passwd first.")
    return Account(name, int(uid), int(gid), password_hash)


def is_password_of(password_hash: str, password: str) -> bool:
    crypt = ctypes.CDLL("libcrypt.so.2").crypt
    crypt.argtypes = [ctypes.c_char_p, ctypes.c_char_p]
    crypt.restype = ctypes.c_char_p
    return crypt(password.encode(errors="surrogateescape"), password_hash.encode()) == password_hash.encode()


def check_login(root: Path) -> None:
    advice = (
        "Install proscenio, set up its login screen in Settings, System, Optional features, restart and log in "
        "once."
    )
    if not (root / HOME_MODULE).is_file():
        raise UnsupportedSystemError(f"/{HOME_MODULE} is missing. {advice}")
    display_manager = root / "etc/systemd/system/display-manager.service"
    if not display_manager.is_symlink() or display_manager.readlink().name != "greetd.service":
        raise UnsupportedSystemError(f"greetd does not start the login screen. {advice}")
    configuration = root / "etc/greetd/config.toml"
    text = configuration.read_text() if configuration.is_file() else ""
    if not re.search(rf"^\s*command\s*=.*{GREETER_FILES}", text, re.MULTILINE):
        raise UnsupportedSystemError(f"greetd does not show the proscenio login screen. {advice}")
    if re.search(r"^\s*\[initial_session\]", text, re.MULTILINE):
        raise UnsupportedSystemError("/etc/greetd/config.toml logs in without a password, remove [initial_session].")
    if not (root / "usr/lib/libtss2-esys.so.0").exists():
        raise UnsupportedSystemError("The TPM needs a package: run sudo pacman -S tpm2-tss in the installed system.")


def read_shell_variables(files: list[Path], *names: str) -> dict[str, list[str]]:
    script = 'names=$1; shift; for file in "$@"; do source "$file"; done\n'
    script += 'for name in $names; do declare -n value=$name; printf "%s\\n" "$name" "${value[*]}"; done'
    command_prefix = []
    if os.geteuid() == 0:
        command_prefix = ["setpriv", f"--reuid={NOBODY_ID}", f"--regid={NOBODY_ID}", "--clear-groups", "--no-new-privs"]
    result = subprocess.run(
        [*command_prefix, "bash", "-c", script, "bash", " ".join(names), *map(str, files)],
        stdin=subprocess.DEVNULL,
        capture_output=True,
        text=True,
        check=False,
        env={"PATH": "/usr/bin"},
    )
    lines = result.stdout.splitlines()
    if result.returncode or len(lines) != 2 * len(names):
        raise UnsupportedSystemError(f"{files[0].name} could not be read. {result.stderr.strip()}")
    return {name: value.split() for name, value in zip(lines[::2], lines[1::2], strict=True)}


def find_preset(root: Path) -> Path:
    presets = sorted((root / "etc/mkinitcpio.d").glob("*.preset"))
    if len(presets) != 1:
        raise UnsupportedSystemError(f"/etc/mkinitcpio.d has {len(presets)} presets, only one kernel is supported.")
    return presets[0]


def check_preset(root: Path) -> None:
    preset = find_preset(root)
    preset_names = read_shell_variables([preset], "PRESETS")["PRESETS"]
    if not all(re.fullmatch(r"\w+", name) for name in preset_names):
        raise UnsupportedSystemError(f"{preset.name} has PRESETS that were not understood.")
    configurations, command_lines, options = (
        [f"{name}_{kind}" for name in ("ALL", *preset_names)] for kind in ("config", "cmdline", "options")
    )
    values = read_shell_variables([preset], "default_uki", *configurations, *command_lines, *options)
    used_options = {option.partition("=")[0] for name in options for option in values[name]}
    if "default" not in preset_names or not values["default_uki"]:
        raise UnsupportedSystemError(f"{preset.name} builds no unified kernel image: default_uki is not set.")
    if not values["default_uki"][0].startswith("/boot/EFI/Linux/"):
        raise UnsupportedSystemError(f"{preset.name} builds its image outside /boot/EFI/Linux.")
    if any(values[name] for name in configurations) or used_options & {"-c", "--config"}:
        raise UnsupportedSystemError(f"{preset.name} names a configuration of its own, which is not supported.")
    if any(values[name] for name in command_lines) or used_options & {"--cmdline", "--no-cmdline"}:
        raise UnsupportedSystemError(f"{preset.name} sets the kernel command line, which is not supported.")


def rewrite_preset(text: str) -> str:
    return re.sub(r"""^(\w+_uki=["']?)/boot/""", r"\1/efi/", text, flags=re.MULTILINE)


def read_hooks(root: Path) -> list[str]:
    etc = root / "etc"
    files = [etc / "mkinitcpio.conf", *sorted((etc / "mkinitcpio.conf.d").glob("*.conf"))]
    return read_shell_variables(files, "HOOKS")["HOOKS"]


def replace_hooks(hooks: list[str]) -> list[str]:
    unknown_hooks = [hook for hook in hooks if hook not in HOOKS and hook not in REPLACED_HOOKS]
    if unknown_hooks:
        raise UnsupportedSystemError(f"mkinitcpio.conf has the hook {unknown_hooks[0]}, which is not supported.")
    return [hook for hook in HOOKS if hook in REQUIRED_HOOKS or hook in hooks]


def split_command_line(text: str) -> list[str]:
    lines = [line for line in text.splitlines() if not line.lstrip().startswith("#")]
    return re.findall(r'(?:[^\s"]|"[^"]*")+', " ".join(lines))


def is_root_option(option: str) -> bool:
    return option.partition("=")[0] in ROOT_OPTIONS


def rewrite_command_line(text: str, root_options: str) -> str:
    kept_options = [option for option in split_command_line(text) if not is_root_option(option)]
    return " ".join([root_options, *kept_options]) + "\n"


def check_encrypted_disks(root: Path, home: str) -> None:
    table = root / "etc/crypttab"
    lines = table.read_text().splitlines() if table.exists() else []
    if any(f"{home}/" in line for line in lines if not line.lstrip().startswith("#")):
        raise UnsupportedSystemError("/etc/crypttab opens a disk with a file of the home, which is closed then.")


def check_secure_boot_keys(root: Path) -> None:
    if (root / "usr/share/secureboot/keys").exists():
        raise UnsupportedSystemError(
            "The Secure Boot keys are in the old folder /usr/share/secureboot. Run sudo sbctl setup --migrate first."
        )


def check_mount_units(root: Path) -> None:
    for pattern in ("home-*.mount", "home-*.automount"):
        for unit in sorted((root / "etc/systemd/system").glob(pattern)):
            raise UnsupportedSystemError(f"{unit.name} mounts a disk inside the home. Use /etc/fstab for it.")


def check_command_line(root: Path) -> None:
    command_line = root / "etc/kernel/cmdline"
    if not command_line.is_file():
        raise UnsupportedSystemError("/etc/kernel/cmdline is missing.")
    for file in (command_line, *sorted((root / "etc/cmdline.d").glob("*.conf"))):
        options = split_command_line(file.read_text())
        if any(option.startswith(("rd.luks", "luks")) for option in options):
            raise UnsupportedSystemError(
                f"{file.name} opens another encrypted disk at the start, which is not supported. Use /etc/crypttab."
            )
        if file != command_line and any(is_root_option(option) for option in options):
            raise UnsupportedSystemError(f"/etc/cmdline.d/{file.name} sets the root file system. Remove that option.")


def decode_fstab_field(field: str) -> str:
    return re.sub(r"\\([0-7]{3})", lambda match: chr(int(match[1], 8)), field)


def normalize_fstab_source(source: str) -> str:
    match = re.fullmatch(r"/dev/disk/by-(uuid|partuuid|label|partlabel)/(.+)", source)
    if match:
        source = f"{match[1].upper()}={match[2]}"
    return decode_fstab_field(source).replace('"', "").lower()


def is_label(line: str) -> bool:
    is_disabled_entry = re.match(r"\s*#\s*\S+\s+(/\S*|none)\s+\S+", line)
    return line.lstrip().startswith("#") and not is_disabled_entry


def rewrite_fstab(
    text: str, system_entries: str, own_sources: set[str], home: str
) -> tuple[str, list[MovedMount]]:
    own_sources = {source.lower() for source in own_sources}
    lines: list[str] = []
    moved_mounts: list[MovedMount] = []
    targets: list[str] = []
    for line in text.splitlines():
        fields = line.split()
        if not fields or line.lstrip().startswith("#"):
            lines.append(line)
            continue
        if len(fields) < 3:
            raise UnsupportedSystemError(f"/etc/fstab has a line that was not understood: {line.strip()}")
        source = normalize_fstab_source(fields[0])
        target = decode_fstab_field(fields[1]).rstrip("/") or "/"
        is_own = source in own_sources
        if fields[2] == "swap":
            if fields[0] != SWAP_FILE:
                raise UnsupportedSystemError(f"/etc/fstab has the swap {fields[0]}, only {SWAP_FILE} is supported.")
            is_own = True
        elif is_own != (target in SYSTEM_MOUNT_POINTS):
            raise UnsupportedSystemError(f"/etc/fstab mounts {fields[0]} on {target}, which is not supported.")
        if is_own:
            if lines and is_label(lines[-1]):
                lines.pop()
            continue
        if f"{home}/" in decode_fstab_field(" ".join(fields[3:4])):
            raise UnsupportedSystemError(f"/etc/fstab mounts {target} with a file of the home, which is closed then.")
        if target == home or f"{decode_fstab_field(fields[0])}/".startswith(f"{home}/"):
            raise UnsupportedSystemError(f"/etc/fstab mounts {fields[0]} on {target}, which is not supported.")
        if target.startswith(f"{home}/"):
            new_path = f"{MOVED_MOUNT_DIRECTORY}/{Path(target).name}"
            moved_mounts.append(MovedMount(target, new_path))
            encoded_path = f"{MOVED_MOUNT_DIRECTORY}/{fields[1].rstrip('/').rpartition('/')[2]}"
            line = re.sub(r"^(\s*\S+\s+)\S+", lambda match: match[1] + encoded_path, line)
            target = new_path
        targets.append(target)
        lines.append(line)
    repeated_targets = [target for target in targets if targets.count(target) > 1]
    for mount in moved_mounts:
        if any(mount.old_path.startswith(f"{other.old_path}/") for other in moved_mounts):
            raise UnsupportedSystemError(f"/etc/fstab mounts {mount.old_path} inside another mounted disk.")
        if MOVED_MOUNT_DIRECTORY in targets:
            raise UnsupportedSystemError(f"{mount.old_path} would move below the disk that is mounted on /mnt.")
    if moved_mounts and repeated_targets:
        raise UnsupportedSystemError(f"Two file systems of /etc/fstab would be mounted on {repeated_targets[0]}.")
    other_entries = re.sub(r"\n{3,}", "\n\n", "\n".join(lines).strip())
    return "\n".join([system_entries.strip(), *([other_entries] if other_entries else [])]) + "\n", moved_mounts


def check_moved_mounts(root: Path, home_subvolume: Path, moved_mounts: list[MovedMount]) -> None:
    for mount in moved_mounts:
        new_directory = root / mount.new_path.lstrip("/")
        is_free = not new_directory.exists(follow_symlinks=False) or (
            new_directory.is_dir(follow_symlinks=False) and not any(new_directory.iterdir())
        )
        if not is_free:
            raise UnsupportedSystemError(f"{mount.new_path} is in use, {mount.old_path} would move there. Remove it.")
        directory = home_subvolume / Path(mount.old_path).relative_to("/home")
        if any(parent.is_symlink() for parent in (directory, *directory.parents)):
            raise UnsupportedSystemError(f"{mount.old_path} in /etc/fstab leads through a symbolic link.")
        if directory.exists() and (not directory.is_dir() or any(directory.iterdir())):
            raise UnsupportedSystemError(
                f"The folder {mount.old_path} has files of its own below the disk that is mounted on it. "
                "Unmount the disk and move them first."
            )


def check_home_directory(home_subvolume: Path, account: Account, moved_mounts: list[MovedMount]) -> None:
    user_name = account.name
    names = sorted(path.name for path in home_subvolume.iterdir())
    if names != [user_name]:
        raise UnsupportedSystemError(f"/home has {', '.join(names) or 'nothing'}, it can only have {user_name}.")
    if not stat.S_ISDIR((home_subvolume / user_name).lstat().st_mode):
        raise UnsupportedSystemError(f"/home/{user_name} is not a folder.")
    home = home_subvolume / user_name
    if home.stat().st_uid != account.uid:
        raise UnsupportedSystemError(f"/home/{user_name} does not belong to {user_name}. Run sudo chown on it first.")
    changed_paths = {home, *home.iterdir()}
    for mount in moved_mounts:
        directory = home_subvolume / Path(mount.old_path).relative_to("/home")
        changed_paths |= {path for path in (directory, *directory.parents) if path.is_relative_to(home)}
    for path in sorted(changed_paths):
        if has_inode_flags(path) and read_inode_flags(path) & FS_PROTECTION_FL:
            name = path.relative_to(home_subvolume)
            raise UnsupportedSystemError(f"/home/{name} is protected from changes. Run sudo chattr -ia on it first.")


def measure_swap_file(root: Path, fstab: str) -> tuple[int, int]:
    file = root / SWAP_FILE.lstrip("/")
    if not file.is_file():
        has_entry = re.search(rf"^\s*{SWAP_FILE}\s", fstab, re.MULTILINE)
        memory_bytes = os.sysconf("SC_PHYS_PAGES") * os.sysconf("SC_PAGE_SIZE")
        return 0, memory_bytes // GIB + 1 if has_entry else 0
    with file.open("rb") as stream:
        stream.seek(SWAP_SIGNATURE_OFFSET)
        if stream.read(len(SWAP_SIGNATURE)) != SWAP_SIGNATURE:
            raise UnsupportedSystemError(
                f"{SWAP_FILE} does not look unused, the system may be hibernated. Start it and shut it down."
            )
    status = file.stat()
    return status.st_blocks * 512, -(-status.st_size // GIB)


def inspect_system(
    source: Path,
    subvolume_listing: str,
    own_sources: set[str],
    has_leftovers: bool,
    used_bytes: int,
    system_bytes: int,
    space_bytes: int,
) -> InstalledSystem:
    root = source / "@"
    if not (root / "etc/arch-release").exists():
        raise UnsupportedSystemError("The btrfs partition has no Arch Linux in the subvolume @.")
    account = read_account(root / "etc")
    check_subvolumes(subvolume_listing, account.name, has_leftovers)
    check_login(root)
    check_preset(root)
    check_command_line(root)
    check_secure_boot_keys(root)
    check_mount_units(root)
    check_encrypted_disks(root, f"/home/{account.name}")
    replace_hooks(read_hooks(root))
    fstab = (root / "etc/fstab").read_text()
    _, moved_mounts = rewrite_fstab(fstab, "", own_sources, f"/home/{account.name}")
    check_home_directory(source / "@home", account, moved_mounts)
    check_moved_mounts(root, source / "@home", moved_mounts)
    swap_file_bytes, swap_gib = measure_swap_file(root, fstab)
    system = InstalledSystem(
        user_name=account.name,
        password_hash=account.password_hash,
        space_bytes=space_bytes,
        used_bytes=used_bytes - swap_file_bytes,
        system_bytes=system_bytes,
        swap_gib=swap_gib,
        has_sbctl=(root / "usr/bin/sbctl").exists(),
    )
    if not system.find_system_range(0):
        raise UnsupportedSystemError(
            f"The partition is too full: the system needs {system.find_system_minimum(0)} GiB beside the files "
            f"that stay, and at most {system.find_system_maximum()} GiB can be freed."
        )
    return system


def open_inode(path: Path) -> int:
    return os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK | os.O_NOATIME)


def has_inode_flags(path: Path) -> bool:
    return path.exists(follow_symlinks=False) and (path.is_dir(follow_symlinks=False) or is_regular_file(path))


def is_regular_file(path: Path) -> bool:
    return stat.S_ISREG(path.lstat().st_mode)


def read_inode_flags(path: Path) -> int:
    descriptor = open_inode(path)
    try:
        return int.from_bytes(fcntl.ioctl(descriptor, FS_IOC_GETFLAGS, bytes(8))[:4], sys.byteorder)
    finally:
        os.close(descriptor)


def is_no_cow(path: Path) -> bool:
    return bool(read_inode_flags(path) & FS_NOCOW_FL)


def add_inode_flags(path: Path, added_flags: int) -> None:
    flags = read_inode_flags(path) | added_flags
    descriptor = open_inode(path)
    try:
        fcntl.ioctl(descriptor, FS_IOC_SETFLAGS, flags.to_bytes(8, sys.byteorder))
    finally:
        os.close(descriptor)


def walk(directory: Path) -> Iterator[tuple[str, list[str], list[str]]]:
    def stop(error: OSError) -> None:
        raise error

    return os.walk(directory, onerror=stop)


def copy_protection(source: Path, target: Path) -> None:
    for directory, _, names in walk(source):
        for path in (Path(directory), *(Path(directory, name) for name in names)):
            flags = read_inode_flags(path) & FS_PROTECTION_FL if has_inode_flags(path) else 0
            copied_path = target / path.relative_to(source)
            if flags and has_inode_flags(copied_path):
                add_inode_flags(copied_path, flags)


def create_no_cow_entries(source: Path, target: Path) -> None:
    # btrfs accepts the attribute on an empty file only, and a new file inherits it from its folder.
    for directory, _, names in walk(source):
        source_directory = Path(directory)
        target_directory = target / source_directory.relative_to(source)
        is_directory_no_cow = is_no_cow(source_directory)
        if is_directory_no_cow:
            target_directory.mkdir(parents=True, exist_ok=True)
            add_inode_flags(target_directory, FS_NOCOW_FL)
        for name in names:
            file = source_directory / name
            if is_directory_no_cow or not is_regular_file(file) or not is_no_cow(file):
                continue
            target_directory.mkdir(parents=True, exist_ok=True)
            (target_directory / name).touch()
            add_inode_flags(target_directory / name, FS_NOCOW_FL)


def move_home_to_root(subvolume: Path, user_name: str) -> None:
    # The home may hold an entry with the name of its user.
    moved_home = subvolume / MOVED_HOME
    (subvolume / user_name).rename(moved_home)
    status = moved_home.lstat()
    for entry in list(moved_home.iterdir()):
        entry.rename(subvolume / entry.name)
    os.chown(subvolume, status.st_uid, status.st_gid)
    shutil.copystat(moved_home, subvolume)
    moved_home.rmdir()


def link_moved_mounts(home: Path, home_path: str, moved_mounts: list[MovedMount]) -> None:
    status = home.lstat()
    for mount in moved_mounts:
        link = home / Path(mount.old_path).relative_to(home_path)
        if not link.is_dir():
            continue
        link.rmdir()
        link.symlink_to(mount.new_path)
        os.chown(link, status.st_uid, status.st_gid, follow_symlinks=False)


def describe_entry(path: Path) -> tuple:
    status = path.lstat()
    entry = (status.st_mode, status.st_uid, status.st_gid)
    return entry if stat.S_ISDIR(status.st_mode) else (*entry, status.st_size, status.st_mtime_ns, status.st_nlink)


def find_differences(old_home: Path, new_home: Path, ignored_paths: set[str]) -> Iterator[str]:
    if describe_entry(old_home) != describe_entry(new_home):
        yield "."
    for directory, directory_names, names in walk(old_home):
        relative_directory = Path(directory).relative_to(old_home)
        new_names = os.listdir(new_home / relative_directory)
        for name in sorted({*directory_names, *names, *new_names}):
            path = relative_directory / name
            if str(path) in ignored_paths:
                continue
            files = old_home / path, new_home / path
            if not all(map(os.path.lexists, files)) or describe_entry(files[0]) != describe_entry(files[1]):
                yield str(path)
                directory_names[:] = [entry for entry in directory_names if entry != name]
        directory_names[:] = [name for name in directory_names if str(relative_directory / name) not in ignored_paths]


def find_encryption_state(metadata: dict) -> str:
    if "requirements" not in metadata["config"]:
        return "done"
    segments = metadata["segments"].values()
    has_encrypted_part = any(
        segment["type"] == "crypt" and not any(flag.startswith("backup") for flag in segment.get("flags", []))
        for segment in segments
    )
    return "running" if has_encrypted_part else "initialized"


def read_own_sources() -> set[str]:
    return set(sys.stdin.read().splitlines())


def print_layout(*contents: str) -> None:
    table = json.load(sys.stdin)["partitiontable"]
    layout = find_layout(table, dict(content.rsplit("=", 1) for content in contents))
    print(*(value.name.lower() if isinstance(value, Phase) else value for value in vars(layout).values()))


def print_system(source: str, subvolume_listing: str, phase: str, has_enrolled_keys: str, *sizes: str) -> None:
    has_leftovers = phase == Phase.COPYING.name.lower()
    system = inspect_system(Path(source), subvolume_listing, read_own_sources(), has_leftovers, *map(int, sizes))
    print(json.dumps(asdict(replace(system, has_enrolled_keys=has_enrolled_keys == "yes"))))


def print_account(root: str, user_name: str) -> None:
    account = read_account(Path(root, "etc"), user_name)
    print(account.name, account.password_hash)


def print_kernel_image(root: str) -> None:
    for preset in sorted(Path(root, "etc/mkinitcpio.d").glob("*.preset")):
        image = read_shell_variables([preset], "default_uki")["default_uki"]
        if image:
            print(preset.relative_to(root), re.sub("^/boot/", "/efi/", image[0]))
            return
    raise UnsupportedSystemError("No preset in /etc/mkinitcpio.d builds a unified kernel image.")


def check_password() -> None:
    password_hash, password = sys.stdin.read().split("\n", 1)
    if not is_password_of(password_hash, password):
        raise UnsupportedSystemError("That is not the password of the user.")


def check_sizes(system_gib: str, swap_gib: str) -> None:
    sizes = InstalledSystem(**json.load(sys.stdin)).find_system_range(int(swap_gib))
    if not sizes:
        raise UnsupportedSystemError(f"There is no room for {swap_gib} GiB of swap.")
    if int(system_gib) not in sizes:
        raise UnsupportedSystemError(f"Use {sizes[0]} to {sizes[-1]} with {swap_gib} GiB of swap.")


def print_fstab(old_fstab: str, system_entries: str, home: str) -> None:
    text, _ = rewrite_fstab(Path(old_fstab).read_text(), system_entries, read_own_sources(), home)
    print(text, end="")


def print_preset(preset: str) -> None:
    print(rewrite_preset(Path(preset).read_text()), end="")


def print_command_line(root: str, root_options: str) -> None:
    print(rewrite_command_line(Path(root, "etc/kernel/cmdline").read_text(), root_options), end="")


def print_hooks(root: str) -> None:
    print(f"HOOKS=({' '.join(replace_hooks(read_hooks(Path(root))))})")


def print_encryption_state() -> None:
    print(find_encryption_state(json.load(sys.stdin)))


def print_key_slots() -> None:
    for slot in json.load(sys.stdin)["keyslots"]:
        print(slot)


def print_tokens() -> None:
    for token in json.load(sys.stdin)["tokens"]:
        print(token)


def prepare_home(subvolume: str, user_name: str, old_fstab: str) -> None:
    home = f"/home/{user_name}"
    _, moved_mounts = rewrite_fstab(Path(old_fstab).read_text(), "", read_own_sources(), home)
    move_home_to_root(Path(subvolume), user_name)
    link_moved_mounts(Path(subvolume), home, moved_mounts)


def compare_homes(old_home: str, new_home: str, user_name: str, old_fstab: str) -> None:
    home = f"/home/{user_name}"
    _, moved_mounts = rewrite_fstab(Path(old_fstab).read_text(), "", read_own_sources(), home)
    ignored_paths = {str(Path(mount.old_path).relative_to(home)) for mount in moved_mounts}
    differences = list(islice(find_differences(Path(old_home), Path(new_home), ignored_paths), SHOWN_DIFFERENCE_COUNT))
    if differences:
        raise UnsupportedSystemError("These entries differ from the old home:\n" + "\n".join(differences))


COMMANDS = {
    "layout": print_layout,
    "system": print_system,
    "account": print_account,
    "kernel-image": print_kernel_image,
    "check-password": check_password,
    "check-sizes": check_sizes,
    "fstab": print_fstab,
    "preset": print_preset,
    "command-line": print_command_line,
    "hooks": print_hooks,
    "encryption-state": print_encryption_state,
    "key-slots": print_key_slots,
    "tokens": print_tokens,
    "copy-protection": lambda source, target: copy_protection(Path(source), Path(target)),
    "create-no-cow-entries": lambda source, target: create_no_cow_entries(Path(source), Path(target)),
    "prepare-home": prepare_home,
    "compare-homes": compare_homes,
}


def main() -> int:
    try:
        COMMANDS[sys.argv[1]](*sys.argv[2:])
    except UnsupportedSystemError as error:
        print(error, file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
