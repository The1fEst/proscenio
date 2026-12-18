from collections.abc import Callable
from dataclasses import dataclass
from typing import TYPE_CHECKING

import answers as rules
from answers import DiskChoice
from editors import (
    ApplicationEditor,
    DiskEditor,
    DotfilesEditor,
    Editor,
    EncryptionEditor,
    HostNameEditor,
    KernelEditor,
    KeyboardEditor,
    LocaleEditor,
    PasswordEditor,
    RecoveryKeyEditor,
    RootPasswordEditor,
    SecureBootEditor,
    SwapEditor,
    SystemSizeEditor,
    TimeZoneEditor,
    UserEditor,
    VideoDriverEditor,
)

if TYPE_CHECKING:
    from menu import InstallerApp

LABEL_WIDTH = 14


@dataclass(frozen=True)
class Item:
    name: str
    read_value: Callable[["InstallerApp"], str]
    explanation: str
    editor: type[Editor] | None
    has_search: bool = False


def read_disk(app: "InstallerApp") -> str:
    choice = app.answers.disk_choice
    if choice is None:
        return "required"
    if choice.is_installed:
        return f"{choice.disk.name}, {'started' if choice.is_started else 'in place'}"
    return f"{choice.disk.name}, {'whole disk' if choice.is_whole else 'free space'}"


def read_system_size(app: "InstallerApp") -> str:
    if not app.answers.encryption.has_home_partition:
        return "everything"
    if app.answers.disk_choice is None:
        return "after the disk"
    return f"{app.answers.system_gib} GiB"


def read_swap(app: "InstallerApp") -> str:
    return "after the disk" if app.answers.disk_choice is None else f"{app.answers.swap_gib} GiB"


def read_password(app: "InstallerApp") -> str:
    return "password given" if app.answers.user_password else "required"


def read_installation(app: "InstallerApp") -> str:
    missing_count = len(rules.find_missing_items(app.answers))
    return f"{missing_count} missing" if missing_count else "ready"


def read_applications(app: "InstallerApp") -> str:
    count = len(app.answers.applications)
    if count == len(rules.APPLICATIONS):
        value = "all"
    else:
        value = f"{count} of {len(rules.APPLICATIONS)}" if count else "none"
    font_count = len(app.answers.fonts)
    if font_count:
        value += f", {font_count} font{'s' if font_count > 1 else ''}"
    return value


def read_keyboard(app: "InstallerApp") -> str:
    return ", ".join(layout.label for layout in app.answers.layouts)


DISK_ITEM = Item(
    "Disk",
    read_disk,
    "Where Arch Linux goes: a whole disk or the free space of one. An installed Arch Linux can also be encrypted "
    "in place.",
    DiskEditor,
)
SYSTEM_SIZE_ITEM = Item("System size", read_system_size, SystemSizeEditor.EXPLANATION, SystemSizeEditor)
SWAP_ITEM = Item("Swap", read_swap, "", SwapEditor)
SECURE_BOOT_ITEM = Item(
    "Secure Boot", lambda app: "yes" if app.answers.has_secure_boot else "no", "", SecureBootEditor
)
ITEMS = [
    Item(
        "Keyboard",
        read_keyboard,
        "The keyboard layouts of the desktop in their order. The first one is used at once here, so set it "
        "before typing a password.",
        KeyboardEditor,
        has_search=True,
    ),
    Item(
        "Language",
        lambda app: app.answers.locale,
        "The language of the system, and how it writes dates and numbers.",
        LocaleEditor,
        has_search=True,
    ),
    Item(
        "Time zone",
        lambda app: app.answers.time_zone,
        "Found by city, region, country or offset, such as +5.",
        TimeZoneEditor,
        has_search=True,
    ),
    Item(
        "Encryption",
        lambda app: app.answers.encryption.summary,
        "What protects the files when someone else has the disk or the computer. Two of the choices need a TPM 2.",
        EncryptionEditor,
    ),
    DISK_ITEM,
    SYSTEM_SIZE_ITEM,
    SWAP_ITEM,
    Item(
        "User",
        lambda app: app.answers.user_name or "required",
        "Your name and password, which sudo asks for too.",
        UserEditor,
    ),
    Item(
        "Root password",
        lambda app: "password given" if app.answers.root_password else "locked",
        RootPasswordEditor.EXPLANATION,
        RootPasswordEditor,
    ),
    Item(
        "Host name",
        lambda app: app.answers.host_name,
        "The name of this computer in the network.",
        HostNameEditor,
    ),
    Item(
        "Kernel",
        lambda app: app.answers.kernel.name,
        "The Linux kernel of the new system.",
        KernelEditor,
    ),
    Item(
        "Video drivers",
        lambda app: " ".join(app.answers.video_drivers),
        "The drivers for the graphics cards that were found.",
        VideoDriverEditor,
        has_search=True,
    ),
    Item(
        "Applications",
        read_applications,
        "Bluetooth, printing, the firewall and more fonts. Sound (PipeWire) is always installed, the desktop needs it.",
        ApplicationEditor,
    ),
    Item(
        "Dotfiles",
        lambda app: app.answers.dotfiles,
        "Configs for Hyprland and the apps from another repository, on top of the shell.",
        DotfilesEditor,
    ),
    SECURE_BOOT_ITEM,
    Item("Install", read_installation, "", None),
]
TYPING_ITEM = Item(
    "Keyboard",
    read_keyboard,
    "The first layout is used at once here, so set it before typing a password. The installed system keeps its own "
    "layouts.",
    KeyboardEditor,
    has_search=True,
)
PASSWORD_ITEM = Item(
    "User",
    read_password,
    "The password that logs in to the installed system. It opens the encrypted home from then on.",
    PasswordEditor,
)
CONVERSION_ITEMS = [
    TYPING_ITEM,
    DISK_ITEM,
    SYSTEM_SIZE_ITEM,
    SWAP_ITEM,
    PASSWORD_ITEM,
    SECURE_BOOT_ITEM,
    Item("Encrypt", read_installation, "", None),
]
RESUMPTION_ITEMS = [
    TYPING_ITEM,
    DISK_ITEM,
    Item(
        "Recovery key",
        lambda app: "given" if app.answers.recovery_key else "required",
        "The key that was shown before the encryption started.",
        RecoveryKeyEditor,
    ),
    PASSWORD_ITEM,
    Item("Go on", read_installation, "", None),
]


def list_items(choice: DiskChoice | None) -> list[Item]:
    if choice is None or not choice.is_installed:
        return ITEMS
    return RESUMPTION_ITEMS if choice.is_started else CONVERSION_ITEMS
