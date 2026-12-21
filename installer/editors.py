from collections.abc import Callable, Iterable, Sequence
from dataclasses import dataclass
from datetime import UTC, datetime
from typing import TYPE_CHECKING
from zoneinfo import ZoneInfo

from rich.text import Text
from textual.app import ComposeResult
from textual.binding import Binding
from textual.containers import Vertical, VerticalScroll
from textual.message import Message
from textual.widget import Widget
from textual.widgets import Input, OptionList, Static
from textual.widgets.option_list import Option

import answers as rules
from answers import Answers, DiskChoice
from catalog import (
    Layout,
    Locale,
    TimeZone,
    format_offset,
    matches,
    search_layouts,
    search_locales,
    search_time_zones,
)
from conversion import is_password_of
from terminal import (
    Field,
    PlainInput,
    PlainOptionList,
    arrange_parts,
    create_text,
    format_bytes,
    format_option,
)

if TYPE_CHECKING:
    from menu import InstallerApp


class Choice(Message):
    def __init__(self, value: object) -> None:
        super().__init__()
        self.value = value


class SearchList(Vertical):
    BINDINGS = [
        Binding("up", "move('cursor_up')", show=False),
        Binding("down", "move('cursor_down')", show=False),
        Binding("pageup", "move('page_up')", show=False),
        Binding("pagedown", "move('page_down')", show=False),
    ]

    def __init__(self, search: Callable[[str], Iterable[tuple[str, object]]], placeholder: str) -> None:
        super().__init__()
        self.search = search
        self.placeholder = placeholder
        self.values: list[object] = []

    def compose(self) -> ComposeResult:
        yield Field(PlainInput(placeholder=self.placeholder))
        options = PlainOptionList(compact=True)
        options.can_focus = False
        yield options

    def on_mount(self) -> None:
        self.update_options()
        self.query_one(Input).focus()

    def update_options(self, highlighted_index: int = 0) -> None:
        options = self.query_one(OptionList)
        rows = list(self.search(self.query_one(Input).value))
        self.values = [value for _, value in rows]
        options.set_options([create_text(label) for label, _ in rows])
        if rows:
            options.highlighted = min(highlighted_index, len(rows) - 1)

    def highlight(self, value: object) -> None:
        if value in self.values:
            self.query_one(OptionList).highlighted = self.values.index(value)

    def action_move(self, movement: str) -> None:
        getattr(self.query_one(OptionList), f"action_{movement}")()

    def on_input_changed(self, event: Input.Changed) -> None:
        event.stop()
        self.update_options()

    def on_input_submitted(self, event: Input.Submitted) -> None:
        event.stop()
        self.query_one(OptionList).action_select()

    def on_option_list_option_selected(self, event: OptionList.OptionSelected) -> None:
        event.stop()
        self.post_message(Choice(self.values[event.option_index]))


class Editor(Vertical):
    HINTS = "{arrows} choose   Enter take   Esc back"

    class Closed(Message):
        pass

    @property
    def menu(self) -> "InstallerApp":
        return self.app

    @property
    def answers(self) -> Answers:
        return self.menu.answers

    def compose(self) -> ComposeResult:
        yield from arrange_parts(self.create_controls(), self.create_texts(), self.menu.glyphs)

    def create_controls(self) -> Iterable[Widget]:
        raise NotImplementedError

    def create_texts(self) -> Iterable[Widget]:
        return []

    def close(self) -> None:
        self.post_message(self.Closed())


@dataclass(frozen=True)
class Entry:
    label: str
    explanation: str
    value: object = None
    entries: tuple["Entry", ...] = ()
    refusal: str = ""

    def has_value(self, value: object) -> bool:
        return value == self.value or any(entry.has_value(value) for entry in self.entries)


class EntryOption(Option):
    def __init__(self, text: Text, entry: Entry) -> None:
        super().__init__(text)
        self.entry = entry


class ChoiceEditor(Editor):
    BINDINGS = [Binding("escape", "leave_list", show=False)]

    def create_controls(self) -> Iterable[Widget]:
        yield PlainOptionList(compact=True)

    def create_texts(self) -> Iterable[Widget]:
        yield VerticalScroll(Static(id="details"))

    def list_entries(self) -> list[Entry]:
        raise NotImplementedError

    def read_value(self) -> object:
        raise NotImplementedError

    def replace_value(self, value: object) -> None:
        raise NotImplementedError

    def on_mount(self) -> None:
        self.parents: list[Entry] = []
        self.show_entries()
        self.query_one(OptionList).focus()

    @property
    def entries(self) -> Sequence[Entry]:
        return self.parents[-1].entries if self.parents else self.list_entries()

    def show_entries(self, highlighted_entry: Entry | None = None) -> None:
        entries = self.entries
        selected_entry = self.find_selected_entry(entries)
        options = self.query_one(OptionList)
        options.set_options(
            EntryOption(create_text(self.format_entry(entry, entry is selected_entry)), entry) for entry in entries
        )
        highlighted_entry = highlighted_entry or selected_entry
        options.highlighted = entries.index(highlighted_entry) if highlighted_entry else 0

    def find_selected_entry(self, entries: Sequence[Entry]) -> Entry | None:
        return next((entry for entry in entries if entry.has_value(self.read_value())), None)

    def describe_entry(self, entry: Entry) -> str:
        return f"{entry.label} {self.menu.glyphs.pointer}" if entry.entries else entry.label

    def format_entry(self, entry: Entry, is_selected: bool) -> str:
        return format_option(self.describe_entry(entry), is_selected, self.menu.glyphs)

    def select_entry(self, entry: Entry) -> None:
        self.replace_value(entry.value)
        self.close()

    def action_leave_list(self) -> None:
        if self.parents:
            self.show_entries(self.parents.pop())
        else:
            self.close()

    def on_option_list_option_highlighted(self, event: OptionList.OptionHighlighted) -> None:
        event.stop()
        entry = event.option.entry
        details = create_text(f"{entry.refusal}\n\n" if entry.refusal else "", "bold red")
        self.query_one("#details", Static).update(details.append(entry.explanation, "not bold default"))

    def on_option_list_option_selected(self, event: OptionList.OptionSelected) -> None:
        event.stop()
        entry = event.option.entry
        if entry.refusal or entry not in self.entries:
            return
        if entry.entries:
            self.parents.append(entry)
            self.show_entries()
            return
        self.select_entry(entry)


class MultipleChoiceEditor(ChoiceEditor):
    HINTS = "Enter add or remove   Esc back"

    def is_checked(self, entry: Entry) -> bool:
        raise NotImplementedError

    def toggle_value(self, value: object) -> None:
        raise NotImplementedError

    def find_selected_entry(self, entries: Sequence[Entry]) -> Entry | None:
        return None

    def format_entry(self, entry: Entry, is_selected: bool) -> str:
        if entry.entries:
            return f"    {self.describe_entry(entry)}"
        return f"{'[x]' if self.is_checked(entry) else '[ ]'} {entry.label}"

    def select_entry(self, entry: Entry) -> None:
        self.toggle_value(entry.value)
        self.show_entries(entry)


class KeyboardEditor(Editor):
    HINTS = "Enter add or remove   F2 move to the front   Tab try it   Esc back"
    BINDINGS = [Binding("f2", "move_to_front", show=False)]

    def create_controls(self) -> Iterable[Widget]:
        yield Static(classes="layouts")
        yield SearchList(self.search, "Search: german, us, colemak")
        yield Field(PlainInput(placeholder="Try the keys here"))

    def create_texts(self) -> Iterable[Widget]:
        yield Static(classes="note")

    def on_mount(self) -> None:
        self.show_choice()

    def search(self, query: str) -> list[tuple[str, Layout]]:
        layouts = search_layouts(self.menu.catalog.layouts, query)
        if not query:
            unused_layouts = [layout for layout in layouts if layout not in self.answers.layouts]
            layouts = self.answers.layouts + unused_layouts
        return [
            (f"{self.describe_position(layout)} {layout.description}, {layout.label}", layout)
            for layout in layouts
        ]

    def describe_position(self, layout: Layout) -> str:
        if layout in self.answers.layouts:
            return f"{self.answers.layouts.index(layout) + 1}"
        return " "

    def show_choice(self) -> None:
        names = [f"{index}. {layout.description}" for index, layout in enumerate(self.answers.layouts, 1)]
        self.query_one(".layouts", Static).update(create_text("\n".join(names), "bold"))
        note = f"Passwords are typed in the first layout, console keymap {self.answers.keymap}."
        if not self.menu.has_exact_keymap:
            note += " The console has no keymap for exactly this layout, try the keys of your password."
        if len(self.answers.layouts) > 1:
            note += " SUPER+Space switches in the desktop."
        if not self.menu.is_console:
            note += " The keys here are still those of your own terminal."
        self.query_one(".note", Static).update(create_text(note))

    def change_layouts(self, layouts: list[Layout], highlighted_index: int) -> None:
        if len(rules.arrange_layouts(layouts)) > rules.MAX_LAYOUT_COUNT:
            self.query_one(".note", Static).update(
                create_text(f"A keyboard has {rules.MAX_LAYOUT_COUNT} layouts at most.", "bold")
            )
            return
        self.menu.set_layouts(layouts)
        self.query_one(SearchList).update_options(highlighted_index)
        self.show_choice()

    def on_choice(self, event: Choice) -> None:
        event.stop()
        highlighted_index = self.query_one(OptionList).highlighted or 0
        layouts = [layout for layout in self.answers.layouts if layout != event.value]
        if event.value not in self.answers.layouts:
            layouts.append(event.value)
        if layouts:
            self.change_layouts(layouts, highlighted_index)
            self.query_one(SearchList).highlight(event.value)

    def action_move_to_front(self) -> None:
        search_list = self.query_one(SearchList)
        highlighted_index = self.query_one(OptionList).highlighted
        if highlighted_index is None:
            return
        layout = search_list.values[highlighted_index]
        other_layouts = [entry for entry in self.answers.layouts if entry != layout]
        self.change_layouts([layout, *other_layouts], highlighted_index)
        search_list.highlight(layout)


class LocaleEditor(Editor):
    def create_controls(self) -> Iterable[Widget]:
        yield SearchList(self.search, "Search: german, brazil, en_US")

    def on_mount(self) -> None:
        current_locale = next(
            (entry for entry in self.menu.catalog.locales if entry.name == self.answers.locale), None
        )
        self.query_one(SearchList).highlight(current_locale)

    def search(self, query: str) -> list[tuple[str, Locale]]:
        return [
            (self.describe_locale(entry), entry)
            for entry in search_locales(self.menu.catalog.locales, query)
        ]

    def describe_locale(self, entry: Locale) -> str:
        label = f"{entry.description}  {entry.name}"
        return format_option(label, entry.name == self.answers.locale, self.menu.glyphs)

    def on_choice(self, event: Choice) -> None:
        event.stop()
        self.answers.locale = event.value.name
        self.close()


class TimeZoneEditor(Editor):
    def create_controls(self) -> Iterable[Widget]:
        yield SearchList(self.search, "Search: berlin, asia, +5, UTC+5:30")

    def on_mount(self) -> None:
        current_zone = next(
            zone for zone in self.menu.catalog.time_zones if zone.name == self.answers.time_zone
        )
        self.query_one(SearchList).highlight(current_zone)

    def search(self, query: str) -> list[tuple[str, TimeZone]]:
        moment = datetime.now(UTC)
        return [
            (self.describe_zone(zone, moment), zone)
            for zone in search_time_zones(self.menu.catalog.time_zones, query, moment)
        ]

    def describe_zone(self, zone: TimeZone, moment: datetime) -> str:
        local_time = moment.astimezone(ZoneInfo(zone.name))
        label = f"{format_offset(zone.find_offset(moment))}  {local_time:%H:%M}  {zone.name}"
        return format_option(label, zone.name == self.answers.time_zone, self.menu.glyphs)

    def on_choice(self, event: Choice) -> None:
        event.stop()
        self.answers.time_zone = event.value.name
        self.close()


class VideoDriverEditor(Editor):
    HINTS = "Enter add or remove   Esc back"

    def create_controls(self) -> Iterable[Widget]:
        yield SearchList(self.search, "Search: nvidia")

    def create_texts(self) -> Iterable[Widget]:
        driver_names = ", ".join(rules.VIDEO_DRIVERS[driver] for driver in self.menu.computer.video_drivers)
        yield Static(create_text(f"Found in this computer: {driver_names}"), classes="note")

    def search(self, query: str) -> list[tuple[str, str]]:
        return [
            (f"{'[x]' if driver in self.answers.video_drivers else '[ ]'} {description}", driver)
            for driver, description in rules.VIDEO_DRIVERS.items()
            if matches(query, driver, description)
        ]

    def on_choice(self, event: Choice) -> None:
        event.stop()
        drivers = set(self.answers.video_drivers) ^ {event.value}
        if {"nvidia", "nouveau"} <= drivers:
            drivers -= {"nvidia", "nouveau"} - {event.value}
        if drivers:
            self.answers.video_drivers = [driver for driver in rules.VIDEO_DRIVERS if driver in drivers]
        self.query_one(SearchList).update_options(self.query_one(OptionList).highlighted or 0)


class ApplicationEditor(MultipleChoiceEditor):
    def list_entries(self) -> list[Entry]:
        return [
            Entry(
                "Bluetooth",
                "Connects Bluetooth headphones, keyboards and other devices. Off, its service does not start.",
                "bluetooth",
            ),
            Entry(
                "Print service",
                "CUPS, and a program to add printers, which also finds the ones in the network. Without it nothing "
                "prints.",
                "print",
            ),
            Entry(
                "Firewall",
                "ufw stops incoming connections that nothing asked for. Off, it stays installed and inactive. The "
                "settings of the desktop turn it on later.",
                "firewall",
            ),
            Entry(
                "Additional fonts",
                "Fonts for more text than the desktop brings with it. Enter opens the list.",
                entries=(
                    Entry("ttf-liberation", "In place of Arial, Times New Roman and Courier New.", "ttf-liberation"),
                    Entry("ttf-dejavu", "Many symbols. Other fonts fall back on it for what they lack.", "ttf-dejavu"),
                ),
            ),
        ]

    def is_checked(self, entry: Entry) -> bool:
        return entry.value in self.answers.applications or entry.value in self.answers.fonts

    def toggle_value(self, value: str) -> None:
        if value in rules.APPLICATIONS:
            self.answers.applications = rules.toggle_name(rules.APPLICATIONS, self.answers.applications, value)
        else:
            self.answers.fonts = rules.toggle_name(rules.FONTS, self.answers.fonts, value)


class DotfilesEditor(ChoiceEditor):
    def list_entries(self) -> list[Entry]:
        return [Entry(name, explanation, name) for name, explanation in rules.DOTFILES.items()]

    def read_value(self) -> str:
        return self.answers.dotfiles

    def replace_value(self, value: str) -> None:
        self.answers.dotfiles = value


class EncryptionEditor(ChoiceEditor):
    def list_entries(self) -> list[Entry]:
        encryptions = rules.list_encryptions(self.menu.computer.has_tpm)
        return [Entry(encryption.label, encryption.explanation, encryption) for encryption in encryptions]

    def read_value(self) -> rules.Encryption:
        return self.answers.wanted_encryption

    def replace_value(self, value: rules.Encryption) -> None:
        self.menu.replace_encryption(value)


class DiskEditor(Editor):
    def create_controls(self) -> Iterable[Widget]:
        self.choices = rules.list_disk_choices(self.menu.computer, self.answers.wanted_encryption)
        if self.choices:
            labels = [create_text(self.describe_choice(choice)) for choice in self.choices]
            yield PlainOptionList(*labels, compact=True)
            yield Static(id="drawing")

    def create_texts(self) -> Iterable[Widget]:
        if self.choices:
            yield VerticalScroll(Static(id="details"))
        else:
            yield Static(create_text(self.explain_absence()))

    def on_mount(self) -> None:
        if not self.choices:
            self.can_focus = True
            self.focus()
            return
        options = self.query_one(OptionList)
        options.highlighted = 0
        if self.answers.disk_choice in self.choices:
            options.highlighted = self.choices.index(self.answers.disk_choice)
        options.focus()

    def explain_absence(self) -> str:
        minimum_gib = rules.find_minimum_volume_gib(self.answers.wanted_encryption) + rules.ESP_GIB
        return (
            f"No disk is large enough and unused. It needs {minimum_gib} GiB, as a whole disk or as one free "
            "space on a GPT disk. The disk the ISO started from is not offered."
        )

    def describe_choice(self, choice: DiskChoice) -> str:
        place = "whole disk" if choice.is_whole else "free space"
        if choice.is_installed:
            place = "go on encrypting" if choice.is_started else "encrypt in place"
        label = f"{choice.disk.name}  {place}, {format_bytes(choice.size_bytes)}  {choice.disk.model}"
        return format_option(label, choice == self.answers.disk_choice, self.menu.glyphs)

    def on_option_list_option_highlighted(self, event: OptionList.OptionHighlighted) -> None:
        event.stop()
        choice = self.choices[event.option_index]
        drawing = self.menu.draw_disk(choice, *self.menu.choose_sizes(choice))
        self.query_one("#drawing", Static).update(drawing)
        self.query_one("#drawing").display = bool(drawing)
        self.query_one("#details", Static).update(
            Text("\n").join([create_text(choice.disk.model), self.menu.describe_erasure(choice)])
        )

    def on_option_list_option_selected(self, event: OptionList.OptionSelected) -> None:
        event.stop()
        choice = self.choices[event.option_index]
        if choice.is_installed and choice.disk.system.reason:
            return
        self.answers.choose_disk(choice, self.menu.choose_sizes(choice))
        self.close()


class SizeEditor(Editor):
    HINTS = "type a number or {arrows}   Enter take   Esc back"
    BINDINGS = [Binding("up", "step(1)", show=False), Binding("down", "step(-1)", show=False)]
    STEP_GIB = 1

    def create_controls(self) -> Iterable[Widget]:
        yield Field(PlainInput(str(self.read_size())))
        yield Static(classes="error")
        yield Static(id="drawing")

    def create_texts(self) -> Iterable[Widget]:
        yield Static(create_text(self.explain()), classes="note")

    def on_mount(self) -> None:
        self.query_one(Input).focus()

    def explain(self) -> str:
        raise NotImplementedError

    def read_size(self) -> int:
        raise NotImplementedError

    def find_range(self) -> range:
        raise NotImplementedError

    def replace_size(self, size: int) -> tuple[int, int]:
        raise NotImplementedError

    def parse_size(self) -> int | None:
        text = self.query_one(Input).value.strip()
        return int(text) if text.isascii() and text.isdigit() else None

    def on_input_changed(self) -> None:
        size = self.parse_size()
        sizes = self.find_range()
        is_valid = size is not None and size in sizes
        self.query_one(".error", Static).update(create_text("" if is_valid else f"{sizes[0]} to {sizes[-1]} GiB"))
        if is_valid:
            self.query_one("#drawing", Static).update(
                self.menu.draw_disk(self.answers.disk_choice, *self.replace_size(size))
            )

    def action_step(self, direction: int) -> None:
        sizes = self.find_range()
        size = self.parse_size()
        size = self.read_size() if size is None else size + direction * self.STEP_GIB
        field = self.query_one(Input)
        field.value = str(min(max(size, sizes[0]), sizes[-1]))
        field.cursor_position = len(field.value)

    def on_input_submitted(self) -> None:
        size = self.parse_size()
        if size is not None and size in self.find_range():
            self.answers.system_gib, self.answers.swap_gib = self.replace_size(size)
            self.close()


class SystemSizeEditor(SizeEditor):
    STEP_GIB = 10
    EXPLANATION = (
        "GiB for Arch Linux, its programs and the swap file. The encrypted home gets the rest of the space. "
        "The two cannot borrow space from each other later."
    )

    def explain(self) -> str:
        return self.EXPLANATION

    def read_size(self) -> int:
        return self.answers.system_gib

    def find_range(self) -> range:
        answers = self.answers
        return rules.find_system_size_range(answers.disk_choice, answers.swap_gib, answers.encryption)

    def replace_size(self, size: int) -> tuple[int, int]:
        return size, self.answers.swap_gib


class SwapEditor(SizeEditor):
    def explain(self) -> str:
        return self.menu.explain_swap()

    def read_size(self) -> int:
        return self.answers.swap_gib

    def find_range(self) -> range:
        return rules.find_swap_size_range(self.answers.disk_choice, self.answers.system_gib)

    def replace_size(self, size: int) -> tuple[int, int]:
        return self.answers.system_gib, size


class FormEditor(Editor):
    HINTS = "Enter next   Tab change the field   Esc back"

    def list_fields(self) -> list[tuple[str, str, bool]]:
        raise NotImplementedError

    def explain(self) -> str:
        return ""

    def create_controls(self) -> Iterable[Widget]:
        for name, label, is_secret in self.list_fields():
            yield Static(create_text(label), classes="label")
            yield Field(PlainInput(self.read_value(name), password=is_secret, id=name))
        yield Static(classes="error")

    def create_texts(self) -> Iterable[Widget]:
        if self.explain():
            yield Static(create_text(self.explain()), classes="note")

    def on_mount(self) -> None:
        self.query(Input).first().focus()

    def read_value(self, name: str) -> str:
        return getattr(self.answers, name.removesuffix("_repeated"))

    def find_error(self, values: dict[str, str]) -> str:
        raise NotImplementedError

    def on_input_submitted(self, event: Input.Submitted) -> None:
        fields = list(self.query(Input))
        index = fields.index(event.input)
        if index + 1 < len(fields):
            fields[index + 1].focus()
            return
        values = {field.id: field.value for field in fields}
        error = self.find_error(values)
        self.query_one(".error", Static).update(create_text(error))
        if error:
            return
        for name, value in values.items():
            if not name.endswith("_repeated"):
                setattr(self.answers, name, value)
        self.close()


class UserEditor(FormEditor):
    USER_FIELDS = [
        ("user_name", "Name, in lowercase", False),
        ("user_password", "Password", True),
        ("user_password_repeated", "Password again", True),
    ]
    DISK_FIELDS = [
        ("disk_password", "Disk password, empty for the same one", True),
        ("disk_password_repeated", "Disk password again", True),
    ]

    def list_fields(self) -> list[tuple[str, str, bool]]:
        has_disk_password = self.answers.encryption.has_disk_password
        return self.USER_FIELDS + (self.DISK_FIELDS if has_disk_password else [])

    def explain(self) -> str:
        return self.answers.encryption.password_use

    def find_error(self, values: dict[str, str]) -> str:
        error = rules.check_user_name(values["user_name"], self.menu.computer.account_names)
        error = error or rules.check_password(values["user_password"], values["user_password_repeated"])
        disk_password = values.get("disk_password", "")
        repeated_disk_password = values.get("disk_password_repeated", "")
        if not error and (disk_password or repeated_disk_password):
            error = rules.check_password(disk_password, repeated_disk_password)
        return error


class RootPasswordEditor(FormEditor):
    EXPLANATION = (
        "Root is locked without a password, and sudo does its work. With one, root can also log in on a text "
        "console and in the emergency mode of the installed system."
    )

    def list_fields(self) -> list[tuple[str, str, bool]]:
        return [
            ("root_password", "Root password, empty to lock root", True),
            ("root_password_repeated", "Root password again", True),
        ]

    def explain(self) -> str:
        return self.EXPLANATION

    def find_error(self, values: dict[str, str]) -> str:
        password, repeated_password = values["root_password"], values["root_password_repeated"]
        if password:
            return rules.check_password(password, repeated_password)
        return "The two passwords differ." if repeated_password else ""


class PasswordEditor(FormEditor):
    HINTS = "Enter take   Esc back"

    def list_fields(self) -> list[tuple[str, str, bool]]:
        user_name = self.answers.disk_choice.disk.system.user_name or "the user"
        return [("user_password", f"The password of {user_name} in the installed system", True)]

    def find_error(self, values: dict[str, str]) -> str:
        password = values["user_password"]
        password_hash = self.answers.disk_choice.disk.system.password_hash
        error = rules.check_password(password, password)
        if not error and password_hash and not is_password_of(password_hash, password):
            return "That is not the password of the installed system."
        return error


class RecoveryKeyEditor(FormEditor):
    HINTS = "Enter take   Esc back"

    def list_fields(self) -> list[tuple[str, str, bool]]:
        return [("recovery_key", "The recovery key, with its hyphens", False)]

    def find_error(self, values: dict[str, str]) -> str:
        return rules.check_recovery_key(values["recovery_key"])


class HostNameEditor(FormEditor):
    HINTS = "Enter take   Esc back"

    def list_fields(self) -> list[tuple[str, str, bool]]:
        return [("host_name", "The name of this computer in the network", False)]

    def find_error(self, values: dict[str, str]) -> str:
        return rules.check_host_name(values["host_name"])


class KernelEditor(ChoiceEditor):
    def list_entries(self) -> list[Entry]:
        entries = {
            kernel: Entry(kernel.name, kernel.explanation, kernel, refusal=self.find_refusal(kernel))
            for kernel in rules.KERNELS
        }
        cachyos_entries = tuple(entry for kernel, entry in entries.items() if kernel.is_from_cachyos)
        omarchy_entries = tuple(entry for kernel, entry in entries.items() if kernel.is_from_omarchy)
        return [
            *(entry for kernel, entry in entries.items() if not (kernel.is_from_cachyos or kernel.is_from_omarchy)),
            Entry("CachyOS kernels", rules.CACHYOS_EXPLANATION, entries=cachyos_entries),
            Entry("Omarchy kernels", rules.OMARCHY_EXPLANATION, entries=omarchy_entries),
        ]

    def find_refusal(self, kernel: rules.Kernel) -> str:
        if kernel.is_for_anti_cheat and not self.menu.computer.has_tpm:
            return "It cannot be chosen, this computer has no TPM 2 that works."
        return ""

    def read_value(self) -> rules.Kernel:
        return self.answers.kernel

    def replace_value(self, value: rules.Kernel) -> None:
        self.answers.kernel = value


class SecureBootEditor(ChoiceEditor):
    def list_entries(self) -> list[Entry]:
        explanation = self.menu.explain_secure_boot()
        entries = [Entry("yes, with keys of this computer", explanation, True), Entry("no", explanation, False)]
        if self.menu.has_enrolled_keys or self.menu.needs_secure_boot:
            return entries[:1]
        return entries if self.menu.has_secure_boot_tools else entries[1:]

    def read_value(self) -> bool:
        return self.answers.has_secure_boot

    def replace_value(self, value: bool) -> None:
        if not self.menu.needs_secure_boot:
            self.answers.wants_secure_boot = value
