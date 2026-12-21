import json
import re
import secrets
from dataclasses import dataclass, field, replace

from catalog import Layout

MIB = 1024**2
GIB = 1024**3
ESP_GIB = 1
MIN_SYSTEM_GIB = 30
MIN_HOME_GIB = 10
SYSTEM_RESERVE_GIB = 5
MIN_SHRINK_RESERVE_GIB = 5
DEFAULT_SYSTEM_GIB = 100
RECOVERY_LETTERS = "cbdefghijklnrtuv"
MAX_LAYOUT_COUNT = 4
CONVERSION_ANSWERS = ("DISK", "DISK_SPACE", "SYSTEM_GIB", "SWAP_GIB", "USER_PASSWORD", "SECURE_BOOT", "RECOVERY_KEY")
VIDEO_DRIVERS = {
    "amd": "AMD",
    "intel": "Intel",
    "nvidia": "NVIDIA, GTX 16 and RTX 20 or newer",
    "nouveau": "NVIDIA, older cards",
    "virtual": "a virtual machine",
}
APPLICATIONS = ("bluetooth", "print", "firewall")
FONTS = ("ttf-liberation", "ttf-dejavu")
DOTFILES = {
    "none": "Hyprland and the apps start with their own configs, and the settings of proscenio change them.",
    "hypr-dots": "The configs of github.com/The1fEst/hypr-dots for Hyprland, fish, kitty and Dolphin, with the apps "
    "they use, such as Brave, Zed and Mission Center. They go to ~/.local/share/hypr-dots, where git pull and "
    "./install.sh update bring them up to date.",
}


@dataclass(frozen=True)
class Encryption:
    name: str
    label: str
    summary: str
    explanation: str
    password_use: str
    secure_boot_reason: str
    unsigned_boot_risk: str
    needs_tpm: bool = False
    has_home_partition: bool = False
    has_disk_password: bool = False


HOME_ENCRYPTION = Encryption(
    "home",
    "home with your password",
    "home with password",
    "The TPM opens the system at the start, your password opens the home when you log in. A thief cannot read the "
    "home, not even from the whole computer, and reads nothing from the disk alone.",
    "The password logs in, opens the encrypted home and works for sudo. The TPM slows down guessing. Without Secure "
    "Boot choose a longer one.",
    "Without Secure Boot a thief who has the whole computer can read the system partition and try out passwords on "
    "the hash of yours.",
    "A thief who has the whole computer can change them, read the system partition and try out passwords on the hash "
    "of yours.",
    needs_tpm=True,
    has_home_partition=True,
)
PASSWORD_ENCRYPTION = Encryption(
    "password",
    "whole disk, password at every start",
    "password at the start",
    "Every start asks for the disk password, which is yours unless you set another one under User. Without it a thief "
    "can read nothing, neither from the disk nor from the computer, so choose one that is hard to guess.",
    "The user password logs in and works for sudo. The disk password is asked at every start.",
    "Secure Boot keeps others from replacing the boot files that ask for the disk password.",
    "Someone who has the computer for a while can change them and record the disk password.",
    has_disk_password=True,
)
ENCRYPTIONS = (
    HOME_ENCRYPTION,
    Encryption(
        "tpm",
        "whole disk, opens by itself",
        "opens by itself",
        "The TPM opens the disk at the start without a question. It protects a disk that is taken out. In a stolen "
        "computer the files are open to whoever gets past the login screen.",
        "The password logs in and works for sudo. The disk opens without it.",
        "Without Secure Boot a thief who has the whole computer can start something else and read everything on the "
        "disk.",
        "A thief who has the whole computer can change them and read everything on the disk.",
        needs_tpm=True,
    ),
    PASSWORD_ENCRYPTION,
    Encryption(
        "none",
        "none",
        "none",
        "Whoever has the disk or the computer can read and change everything on it.",
        "The password logs in and works for sudo. It does not protect the files on the disk.",
        "Secure Boot keeps others from replacing the boot files. The disk is not encrypted, so they can still read and "
        "change everything else.",
        "They can be changed like everything else on the disk, which is not encrypted.",
    ),
)


@dataclass(frozen=True)
class Kernel:
    name: str
    explanation: str
    can_hibernate: bool = True
    can_hibernate_with_secure_boot: bool = True
    is_for_anti_cheat: bool = False

    @property
    def is_from_cachyos(self) -> bool:
        return self.name.startswith("linux-cachyos")

    @property
    def is_from_omarchy(self) -> bool:
        return self.name.startswith("linux-omarchy")


KERNELS = (
    Kernel("linux", "The current kernel of Arch Linux, for every computer."),
    Kernel(
        "linux-lts",
        "The long-term kernel, which changes little and gets fixes for years. It may not know the newest hardware.",
    ),
    Kernel(
        "linux-zen",
        "Tuned for a desktop that answers quickly and for games, at the cost of throughput. An NVIDIA driver is "
        "built on this computer, at each update too.",
    ),
    Kernel(
        "linux-hardened",
        "Harder to attack, and slower. It cannot hibernate, and the sandboxes of Flatpak and Steam do not start "
        "with its settings. An NVIDIA driver is built on this computer, at each update too.",
        can_hibernate=False,
    ),
    Kernel("linux-cachyos", "The current kernel with the patches of CachyOS and the best optimized build of them."),
    Kernel(
        "linux-cachyos-eac",
        "For games with Easy Anti-Cheat, signed by CachyOS. It needs a TPM 2, the IOMMU and Secure Boot, which it "
        "turns on. It cannot hibernate and loads only the kernel modules of CachyOS.\n\n"
        "The initramfs and the boot entry are not signed. A thief who has the whole computer can change them and "
        "then gets everything that the TPM opens without a password, even with Secure Boot.",
        can_hibernate=False,
        is_for_anti_cheat=True,
    ),
    Kernel("linux-cachyos-lts", "The long-term kernel with the patches of CachyOS. It changes little between updates."),
    Kernel(
        "linux-omarchy",
        "The current kernel with the patches of Omarchy, the BORE CPU scheduler and the ADIOS I/O scheduler.",
        can_hibernate_with_secure_boot=False,
    ),
    Kernel(
        "linux-omarchy-eevdf",
        "The kernel of Omarchy with EEVDF, the CPU scheduler of Linux itself, in place of BORE.",
        can_hibernate_with_secure_boot=False,
    ),
    Kernel(
        "linux-omarchy-muqss",
        "The kernel of Omarchy with the MuQSS CPU scheduler in place of BORE, and without sched_ext.",
        can_hibernate_with_secure_boot=False,
    ),
)
CACHYOS_EXPLANATION = (
    "Kernels tuned for speed on a desktop and in games. They add the repositories of CachyOS to the system, which "
    "then also installs many other programs from there, built for this CPU. The driver for NVIDIA comes ready built."
)
OMARCHY_EXPLANATION = (
    "Kernels tuned for a desktop that answers quickly. They put the whole system on Omarchy: its repository, with "
    "its builds of Hyprland, Mesa, greetd and the NVIDIA driver, and its snapshot of Arch Linux, which updates then "
    "follow instead of the current Arch Linux. The driver for NVIDIA comes ready built. With Secure Boot on, they "
    "lock the kernel down: they cannot hibernate and load only the kernel modules of Omarchy."
)


@dataclass(frozen=True)
class Partition:
    name: str
    size_bytes: int
    content: str


@dataclass(frozen=True)
class InstalledSystem:
    reason: str = ""
    is_started: bool = False
    user_name: str = ""
    password_hash: str = ""
    space_bytes: int = 0
    used_bytes: int = 0
    system_bytes: int = 0
    swap_gib: int = 0
    has_sbctl: bool = False
    has_enrolled_keys: bool = False
    can_start: bool = True

    def find_system_minimum(self, swap_gib: int) -> int:
        return self.system_bytes // GIB + 1 + SYSTEM_RESERVE_GIB + swap_gib

    def find_system_maximum(self) -> int:
        # btrfs needs unused space to move the files out of the part that is cut off.
        reserve_bytes = max(MIN_SHRINK_RESERVE_GIB * GIB, self.space_bytes // 32)
        return (self.space_bytes - self.used_bytes - reserve_bytes) // GIB

    def find_system_range(self, swap_gib: int) -> range:
        return range(self.find_system_minimum(swap_gib), self.find_system_maximum() + 1)

    def choose_default_sizes(self) -> tuple[int, int]:
        swap_gib = min(self.swap_gib, self.find_system_maximum() - self.find_system_minimum(0))
        wanted_gib = self.find_system_minimum(swap_gib) + SYSTEM_RESERVE_GIB
        return min(-(-wanted_gib // 10) * 10, self.find_system_maximum()), swap_gib


@dataclass(frozen=True)
class Disk:
    name: str
    model: str
    size_bytes: int
    free_bytes: int
    partitions: tuple[Partition, ...]
    system: InstalledSystem | None = None


@dataclass(frozen=True)
class Computer:
    has_tpm: bool = False
    is_in_setup_mode: bool = False
    memory_gib: int = 8
    account_names: tuple[str, ...] = ()
    video_drivers: tuple[str, ...] = ("virtual",)
    disks: tuple[Disk, ...] = ()


@dataclass(frozen=True)
class DiskChoice:
    disk: Disk
    is_whole: bool
    is_installed: bool = False

    @property
    def is_started(self) -> bool:
        return self.is_installed and self.disk.system.is_started

    @property
    def size_bytes(self) -> int:
        return self.disk.free_bytes if not (self.is_whole or self.is_installed) else self.disk.size_bytes

    @property
    def volume_gib(self) -> int:
        if self.is_installed:
            return self.disk.system.space_bytes // GIB
        return self.size_bytes // GIB - ESP_GIB


@dataclass
class Answers:
    layouts: list[Layout] = field(default_factory=lambda: [Layout("us", "", "English (US)")])
    keymap: str = "us"
    locale: str = "en_US.UTF-8"
    time_zone: str = "UTC"
    host_name: str = "arch"
    user_name: str = ""
    user_password: str = ""
    root_password: str = ""
    wanted_encryption: Encryption = HOME_ENCRYPTION
    disk_password: str = ""
    disk_choice: DiskChoice | None = None
    system_gib: int = DEFAULT_SYSTEM_GIB
    swap_gib: int = 0
    kernel: Kernel = KERNELS[0]
    video_drivers: list[str] = field(default_factory=list)
    applications: list[str] = field(default_factory=lambda: list(APPLICATIONS))
    fonts: list[str] = field(default_factory=list)
    dotfiles: str = "none"
    wants_secure_boot: bool = False
    recovery_key: str = ""

    @property
    def is_conversion(self) -> bool:
        return self.disk_choice is not None and self.disk_choice.is_installed

    @property
    def encryption(self) -> Encryption:
        return HOME_ENCRYPTION if self.is_conversion else self.wanted_encryption

    @property
    def has_new_recovery_key(self) -> bool:
        return self.encryption.name != "none" and not self.disk_choice.is_started

    @property
    def has_secure_boot(self) -> bool:
        if not self.is_conversion:
            return self.wants_secure_boot or self.kernel.is_for_anti_cheat
        system = self.disk_choice.disk.system
        return system.has_enrolled_keys or (self.wants_secure_boot and system.has_sbctl)

    def choose_disk(self, choice: DiskChoice, sizes: tuple[int, int]) -> None:
        if choice == self.disk_choice:
            return
        was_started = self.disk_choice is not None and self.disk_choice.is_started
        was_installed = self.disk_choice is not None and self.disk_choice.is_installed
        self.disk_choice = choice
        self.system_gib, self.swap_gib = sizes
        if choice.is_started:
            self.recovery_key = ""
        elif was_started:
            self.recovery_key = create_recovery_key()
        if choice.is_installed or was_installed:
            self.user_password = ""


def toggle_name(names: tuple[str, ...], selected_names: list[str], name: str) -> list[str]:
    toggled_names = set(selected_names) ^ {name}
    return [candidate for candidate in names if candidate in toggled_names]


def describe_partition(partition: dict) -> str:
    label = partition.get("label") or partition.get("partlabel") or ""
    kind = partition.get("fstype") or "unknown"
    return f"{kind}, {label}" if label else kind


def parse_computer(description: str, lsblk_text: str, memory_text: str) -> Computer:
    devices = {device["name"]: device for device in json.loads(lsblk_text)["blockdevices"]}
    values = {}
    disks = []
    systems = {}
    for line in description.splitlines():
        name, *fields = line.split("\t")
        if name == "system":
            systems[fields[0]] = InstalledSystem(**json.loads(fields[1]))
            continue
        if name != "disk":
            values[name] = fields[0]
            continue
        device = devices[fields[0]]
        contents = device.get("children", [device] if device["fstype"] else [])
        partitions = tuple(
            Partition(child["name"], child["size"], describe_partition(child)) for child in contents
        )
        disks.append(
            Disk(fields[0], (device["model"] or "").strip(), device["size"], int(fields[1]), partitions)
        )
    if values["tpm"] != "yes":
        systems = {
            name: system if system.is_started else InstalledSystem(reason="The encryption in place needs a TPM 2.")
            for name, system in systems.items()
        }
    memory_kib = int(re.search(r"^MemTotal:\s+(\d+)", memory_text, re.MULTILINE)[1])
    return Computer(
        has_tpm=values["tpm"] == "yes",
        is_in_setup_mode=values["setup_mode"] == "yes",
        account_names=tuple(values["account_names"].split()),
        memory_gib=memory_kib // 1024**2 + 1,
        video_drivers=tuple(values["video_drivers"].split()),
        disks=tuple(replace(disk, system=systems.get(disk.name)) for disk in disks),
    )


def list_encryptions(has_tpm: bool) -> list[Encryption]:
    return [encryption for encryption in ENCRYPTIONS if has_tpm or not encryption.needs_tpm]


def find_minimum_volume_gib(encryption: Encryption) -> int:
    return MIN_SYSTEM_GIB + (MIN_HOME_GIB if encryption.has_home_partition else 0)


def list_disk_choices(computer: Computer, encryption: Encryption) -> list[DiskChoice]:
    minimum_gib = find_minimum_volume_gib(encryption)
    choices = []
    for disk in computer.disks:
        if disk.system:
            choices.append(DiskChoice(disk, is_whole=False, is_installed=True))
        new_choices = [DiskChoice(disk, is_whole) for is_whole in (True, False)]
        choices += [choice for choice in new_choices if choice.volume_gib >= minimum_gib]
    return choices


def find_system_range(volume_gib: int, swap_gib: int, encryption: Encryption) -> range:
    if not encryption.has_home_partition:
        return range(volume_gib, volume_gib + 1)
    return range(MIN_SYSTEM_GIB + swap_gib, volume_gib - MIN_HOME_GIB + 1)


def choose_default_sizes(volume_gib: int, memory_gib: int, encryption: Encryption) -> tuple[int, int]:
    system_gib = volume_gib
    if encryption.has_home_partition:
        system_gib = min(DEFAULT_SYSTEM_GIB, max(volume_gib // 2, MIN_SYSTEM_GIB))
    swap_gib = min(memory_gib, system_gib // 4, system_gib - MIN_SYSTEM_GIB)
    return system_gib, swap_gib


def find_system_size_range(choice: DiskChoice, swap_gib: int, encryption: Encryption) -> range:
    if choice.is_installed:
        return choice.disk.system.find_system_range(swap_gib)
    return find_system_range(choice.volume_gib, swap_gib, encryption)


def find_swap_size_range(choice: DiskChoice, system_gib: int) -> range:
    minimum_gib = choice.disk.system.find_system_minimum(0) if choice.is_installed else MIN_SYSTEM_GIB
    return range(system_gib - minimum_gib + 1)


def choose_sizes(choice: DiskChoice, memory_gib: int, encryption: Encryption) -> tuple[int, int]:
    if choice.is_started or (choice.is_installed and choice.disk.system.reason):
        return 0, 0
    if choice.is_installed:
        return choice.disk.system.choose_default_sizes()
    return choose_default_sizes(choice.volume_gib, memory_gib, encryption)


def create_recovery_key() -> str:
    groups = ("".join(secrets.choice(RECOVERY_LETTERS) for _ in range(8)) for _ in range(8))
    return "-".join(groups)


def check_user_name(name: str, account_names: tuple[str, ...]) -> str:
    if not re.fullmatch(r"[a-z_][a-z0-9_-]{0,31}", name):
        return "Use up to 32 lowercase letters, digits, - and _, starting with a letter or _."
    if name in account_names:
        return "The system uses that name itself."
    return ""


def check_host_name(name: str) -> str:
    if not re.fullmatch(r"[a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?", name):
        return "Use up to 63 lowercase letters, digits and inner hyphens."
    return ""


def check_password(password: str, repeated_password: str) -> str:
    if not password:
        return "Type a password."
    if any(ord(character) < 32 or 127 <= ord(character) < 160 for character in password):
        return "A password cannot have control characters."
    if password != repeated_password:
        return "The two passwords differ."
    return ""


def check_recovery_key(key: str) -> str:
    if not re.fullmatch(rf"([{RECOVERY_LETTERS}]{{8}}-){{7}}[{RECOVERY_LETTERS}]{{8}}", key):
        return "Type all eight groups of eight letters, joined by hyphens."
    return ""


def arrange_layouts(layouts: list[Layout]) -> list[Layout]:
    if layouts and layouts[0].has_latin_letters:
        return layouts
    latin_layout = next((layout for layout in layouts if layout.has_latin_letters), None)
    if latin_layout is None:
        return [Layout("us", "", "English (US)"), *layouts]
    return [latin_layout, *(layout for layout in layouts if layout != latin_layout)]


def find_missing_items(answers: Answers) -> list[str]:
    missing_items = []
    if answers.disk_choice and answers.disk_choice.is_installed:
        if not answers.recovery_key:
            missing_items.append("Recovery key")
        if not answers.user_password:
            missing_items.append("User")
        return missing_items
    if answers.disk_choice is None:
        missing_items.append("Disk")
    if not answers.user_name or not answers.user_password:
        missing_items.append("User")
    return missing_items


def format_answers(answers: Answers) -> str:
    choice = answers.disk_choice
    values = {
        "KEYBOARD_LAYOUTS": ",".join(layout.name for layout in answers.layouts),
        "KEYBOARD_VARIANTS": ",".join(layout.variant for layout in answers.layouts),
        "KEYMAP": answers.keymap,
        "LOCALE": answers.locale,
        "TIME_ZONE": answers.time_zone,
        "HOST_NAME": answers.host_name,
        "USER_NAME": answers.user_name,
        "USER_PASSWORD": answers.user_password,
        "ROOT_PASSWORD": answers.root_password,
        "ENCRYPTION": answers.encryption.name,
        "DISK_PASSWORD": answers.disk_password,
        "DISK": choice.disk.name,
        "DISK_SPACE": "installed" if choice.is_installed else "whole" if choice.is_whole else "free",
        "SYSTEM_GIB": answers.system_gib,
        "SWAP_GIB": answers.swap_gib,
        "KERNEL": answers.kernel.name,
        "VIDEO_DRIVERS": " ".join(answers.video_drivers),
        "APPLICATIONS": " ".join(answers.applications),
        "FONTS": " ".join(answers.fonts),
        "DOTFILES": answers.dotfiles,
        "SECURE_BOOT": "yes" if answers.has_secure_boot else "no",
        "RECOVERY_KEY": answers.recovery_key,
    }
    names = CONVERSION_ANSWERS if choice.is_installed else values
    return "".join(f"{name}={values[name]}\n" for name in names)


def draw_bar(parts: list[tuple[str, int]], width: int, glyphs: str) -> str:
    total = sum(size for _, size in parts)
    bar = ""
    end = 0
    for index, ((_, size), glyph) in enumerate(zip(parts, glyphs, strict=False), 1):
        end += size
        last_cell = min(round(end * width / total), width - len(parts) + index)
        bar += glyph * max(last_cell - len(bar), 1)
    return bar
