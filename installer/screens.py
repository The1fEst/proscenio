import time
from collections.abc import Callable, Iterable
from enum import Enum

from rich.text import Text
from textual.app import ComposeResult
from textual.binding import Binding
from textual.containers import Horizontal, Vertical, VerticalScroll
from textual.screen import Screen
from textual.widget import Widget
from textual.widgets import Input, Log, OptionList, Static
from textual.widgets.option_list import Option

import answers as rules
from backend import Installation, Step
from editors import Editor, SystemSizeEditor, SwapEditor
from items import LABEL_WIDTH, Item, list_items
from terminal import Field, Glyphs, PlainInput, PlainOptionList, arrange_parts, create_text

OUTPUT_LINE_COUNT = 7


class ExitAction(Enum):
    QUIT = "quit"
    PRINT_COMMANDS = "print commands"
    RESTART = "restart"


class Hints(Static):
    def show(self, text: str, glyphs: Glyphs) -> None:
        self.update(create_text(text.replace("{arrows}", glyphs.vertical_arrows)))


class Header(Horizontal):
    def compose(self) -> ComposeResult:
        yield Static(create_text(f"proscenio {self.app.glyphs.separator} Arch Linux", "bold"), id="title")
        yield Static(create_text(self.app.describe_status()), id="status")


class MenuScreen(Screen):
    BINDINGS = [
        Binding("escape", "leave_editor", show=False),
        Binding("slash", "search", show=False),
    ]

    def compose(self) -> ComposeResult:
        yield Header()
        with Horizontal(id="content"):
            yield PlainOptionList(id="items", compact=True)
            yield Vertical(id="pane")
        yield Hints()

    def on_mount(self) -> None:
        self.items: list[Item] = []
        self.show_items()
        self.query_one("#items").focus()

    def on_screen_resume(self) -> None:
        self.show_status()
        self.show_items()
        self.show_explanation()

    def show_status(self) -> None:
        self.query_one("#status", Static).update(create_text(self.app.describe_status()))

    def show_items(self) -> None:
        highlighted_name = self.highlighted_item.name if self.items else ""
        self.items = list_items(self.app.answers.disk_choice)
        missing_items = rules.find_missing_items(self.app.answers)
        options = self.query_one("#items", OptionList)
        rows = []
        for item in self.items:
            value = item.read_value(self.app)
            is_missing = item.name in missing_items or (item.editor is None and missing_items)
            row = create_text(f"{item.name:<{LABEL_WIDTH}}", "bold")
            row.append(value, "bold red" if is_missing else "not bold")
            rows.append(Option(row, id=item.name))
        options.set_options([*rows[:-1], Option(" ", disabled=True), rows[-1]])
        names = [item.name for item in self.items]
        options.highlighted = options.get_option_index(highlighted_name) if highlighted_name in names else 0

    @property
    def highlighted_item(self) -> Item:
        options = self.query_one("#items", OptionList)
        return self.find_item(options.get_option_at_index(options.highlighted or 0))

    def find_item(self, option: Option) -> Item:
        return next(item for item in self.items if item.name == option.id)

    def is_editing(self) -> bool:
        return bool(self.query(Editor))

    def explain(self, item: Item) -> Text:
        app = self.app
        if item.editor is None:
            missing_items = rules.find_missing_items(app.answers)
            if missing_items:
                return create_text(f"Still missing: {', '.join(missing_items)}.")
            text = "Shows a summary before anything is changed."
            if app.answers.has_new_recovery_key:
                text = "Shows the recovery key and a summary before anything is changed."
            if app.blocking_network_error:
                text = f"{app.blocking_network_error}\n\nEnter checks the network again."
            return create_text(text)
        if item.name == "Secure Boot":
            return create_text(app.explain_secure_boot())
        if item.name == "System size" and not app.answers.encryption.has_home_partition:
            return create_text(
                "The system, the home and the swap share one partition. A partition of its own for the home comes with "
                "the encryption of the home with your password, which needs a TPM 2."
            )
        choice = app.answers.disk_choice
        explanation = app.explain_swap() if item.name == "Swap" else item.explanation
        if item.name in ("System size", "Swap") and choice is None:
            return create_text(f"Choose the disk first.\n\n{explanation}")
        return create_text(explanation)

    def create_drawings(self, item: Item) -> list[Static]:
        answers = self.app.answers
        names = ["Disk", "Swap"]
        if answers.encryption.has_home_partition:
            names.append("System size")
        if item.name not in names or answers.disk_choice is None:
            return []
        drawing = self.app.draw_disk(answers.disk_choice, answers.system_gib, answers.swap_gib)
        return [Static(drawing)] if drawing else []

    def show_explanation(self) -> None:
        if self.is_editing():
            return
        pane = self.query_one("#pane")
        pane.remove_children()
        item = self.highlighted_item
        pane.mount(*arrange_parts(self.create_drawings(item), [Static(self.explain(item))], self.app.glyphs))
        self.query_one(Hints).show(
            "{arrows} choose   Enter change   / search   Ctrl+C quit, nothing is changed", self.app.glyphs
        )

    def on_option_list_option_highlighted(self, event: OptionList.OptionHighlighted) -> None:
        if event.option_list.id == "items":
            self.show_explanation()

    async def on_option_list_option_selected(self, event: OptionList.OptionSelected) -> None:
        if event.option_list.id == "items":
            await self.open_item(self.find_item(event.option))

    async def action_search(self) -> None:
        if self.highlighted_item.has_search and not self.is_editing():
            await self.open_item(self.highlighted_item)

    async def open_item(self, item: Item) -> None:
        app = self.app
        await self.action_leave_editor()
        if item.editor is None:
            if app.blocking_network_error:
                app.repeat_network_check()
            elif not rules.find_missing_items(app.answers):
                app.push_screen(RecoveryKeyScreen() if app.answers.has_new_recovery_key else SummaryScreen())
            return
        needs_disk = item.editor in (SystemSizeEditor, SwapEditor)
        if needs_disk and app.answers.disk_choice is None:
            return
        if item.editor is SystemSizeEditor and not app.answers.encryption.has_home_partition:
            return
        pane = self.query_one("#pane")
        await pane.remove_children()
        editor = item.editor()
        await pane.mount(editor)
        self.query_one("#items").can_focus = False
        self.query_one(Hints).show(editor.HINTS, app.glyphs)

    async def action_leave_editor(self) -> None:
        if not self.is_editing():
            return
        await self.query_one("#pane").remove_children()
        items = self.query_one("#items", OptionList)
        items.can_focus = True
        items.focus()
        self.show_items()
        self.show_explanation()

    async def on_editor_closed(self) -> None:
        await self.action_leave_editor()


class PageScreen(Screen):
    BINDINGS = [
        Binding("pageup", "scroll_page('up')", show=False),
        Binding("pagedown", "scroll_page('down')", show=False),
    ]

    def compose(self) -> ComposeResult:
        controls = Vertical(*self.create_controls(), classes="controls")
        texts = VerticalScroll(*self.create_texts(), classes="page")
        yield Header()
        yield from arrange_parts([controls], [texts], self.app.glyphs)
        yield Hints()

    def create_controls(self) -> Iterable[Widget]:
        raise NotImplementedError

    def create_texts(self) -> Iterable[Widget]:
        raise NotImplementedError

    def action_scroll_page(self, direction: str) -> None:
        getattr(self.query_one(".page"), f"scroll_page_{direction}")()


class RecoveryKeyScreen(PageScreen):
    BINDINGS = [Binding("escape", "app.pop_screen", show=False)]

    def create_controls(self) -> Iterable[Widget]:
        groups = self.app.answers.recovery_key.split("-")
        yield Static(create_text("Recovery key", "bold"))
        yield Static(create_text(f"{'-'.join(groups[:4])}-\n{'-'.join(groups[4:])}", "bold"), id="recovery-key")
        yield Static(create_text("To go on, type its last group:"))
        yield Field(PlainInput())
        yield Static(classes="error")

    def create_texts(self) -> Iterable[Widget]:
        yield Static(
            create_text(
                "Write this down and keep it away from this computer. It opens the encrypted disk when the "
                "password or the TPM cannot, for example after a firmware update. "
                "It cannot be shown after the installation."
                + (" After a power cut the encryption goes on only with it." if self.app.is_conversion else "")
            )
        )

    def on_mount(self) -> None:
        self.query_one(Hints).show("Enter go on   Esc back to the menu", self.app.glyphs)
        self.query_one(Input).focus()

    def on_input_submitted(self, event: Input.Submitted) -> None:
        if event.value.strip().lower() != self.app.answers.recovery_key.rpartition("-")[2]:
            self.query_one(".error", Static).update(create_text("That is not the last group."))
            return
        self.app.switch_screen(SummaryScreen())


class SummaryScreen(PageScreen):
    BINDINGS = [Binding("escape", "app.pop_screen", show=False)]

    @property
    def expected_word(self) -> str:
        choice = self.app.answers.disk_choice
        return choice.disk.name if choice.is_whole or choice.is_installed else "yes"

    def create_controls(self) -> Iterable[Widget]:
        app = self.app
        choice = app.answers.disk_choice
        question = f"Type {self.expected_word} to "
        if choice.is_installed:
            question += "go on:" if choice.is_started else "encrypt the system on it:"
        else:
            question += f"erase {choice.disk.name} and install:" if choice.is_whole else "install:"
        yield Static(create_text(question))
        yield Field(PlainInput())
        yield Static(classes="error")
        drawing = app.draw_disk(choice, app.answers.system_gib, app.answers.swap_gib)
        if drawing:
            yield Static(drawing)

    def create_texts(self) -> Iterable[Widget]:
        app = self.app
        choice = app.answers.disk_choice
        rows = [f"{item.name:<{LABEL_WIDTH}}{item.read_value(app)}" for item in list_items(choice)[:-1]]
        description = app.describe_plan(choice) if choice.is_installed else app.describe_erasure(choice)
        yield Static(description, classes="gap")
        yield Static(create_text("\n".join(rows)))

    def on_mount(self) -> None:
        action = "start" if self.app.is_conversion else "install"
        self.query_one(Hints).show(
            f"Enter {action}   PgUp PgDn scroll   Esc back to the menu", self.app.glyphs
        )
        self.query_one(Input).focus()

    def on_input_submitted(self, event: Input.Submitted) -> None:
        if event.value.strip() != self.expected_word:
            self.query_one(".error", Static).update(create_text(f"That is not {self.expected_word}."))
            return
        self.app.start_installation()


class ProgressScreen(Screen):
    BINDINGS = [Binding("l", "open_log", show=False)]

    def __init__(self, installation: Installation, steps: list[Step]) -> None:
        super().__init__()
        self.installation = installation
        self.steps = steps
        self.start_time = time.monotonic()
        self.is_interrupt_pending = False

    def compose(self) -> ComposeResult:
        yield Header()
        yield Static(id="steps")
        yield Static(id="output")
        yield Hints()

    def on_mount(self) -> None:
        self.show_hints()
        self.progress_timer = self.set_interval(0.5, self.update_progress)
        self.update_progress()

    def show_hints(self) -> None:
        self.query_one(Hints).show("l the full log   Ctrl+C stop", self.app.glyphs)

    def describe_steps(self) -> Text:
        glyphs = self.app.glyphs
        step_titles = [step.title for step in self.steps]
        done_titles = [title for title in self.installation.log.titles if title in step_titles]
        seconds = int(time.monotonic() - self.start_time)
        action = "Encrypting" if self.app.is_conversion else "Installing"
        text = create_text(f"{action}, {seconds // 60}:{seconds % 60:02}\n\n", "bold")
        for step in self.steps:
            is_current = bool(done_titles) and step.title == done_titles[-1]
            marker = glyphs.pointer if is_current else glyphs.check if step.title in done_titles else ""
            text.append(f"{marker:<3}{step.title}\n", "bold" if is_current else "")
        current_step = next((step for step in self.steps if done_titles and step.title == done_titles[-1]), None)
        if current_step and current_step.interruption:
            text.append(f"\n{current_step.interruption}\n")
        return text

    def update_progress(self) -> None:
        return_code = self.installation.poll()
        self.installation.log.read()
        self.query_one("#steps", Static).update(self.describe_steps())
        line_count = min(self.query_one("#output").size.height or OUTPUT_LINE_COUNT, OUTPUT_LINE_COUNT)
        output = [line for line in self.installation.log.lines if line][-line_count:]
        width = max(self.size.width - 2, 20)
        self.query_one("#output", Static).update(create_text("\n".join(line[:width] for line in output)))
        if return_code is not None:
            self.progress_timer.stop()
            self.app.finish_installation(self.installation, return_code)

    def action_open_log(self) -> None:
        self.app.push_screen(LogScreen(self.installation))

    def interrupt(self) -> None:
        if not self.is_interrupt_pending:
            self.is_interrupt_pending = True
            self.query_one(Hints).show(
                "Ctrl+C again stops the encryption, which can go on later"
                if self.app.is_conversion
                else "Ctrl+C again stops the installation and leaves the disk unfinished",
                self.app.glyphs,
            )
            self.interrupt_timer = self.set_timer(5, self.forget_interrupt)
            return
        self.interrupt_timer.stop()
        self.query_one(Hints).show("Stopping, this takes a moment", self.app.glyphs)
        self.installation.interrupt()

    def forget_interrupt(self) -> None:
        self.is_interrupt_pending = False
        self.show_hints()


class LogScreen(Screen):
    BINDINGS = [Binding("escape,l,q", "app.pop_screen", show=False)]

    def __init__(self, installation: Installation) -> None:
        super().__init__()
        self.installation = installation
        self.line_count = 0

    def compose(self) -> ComposeResult:
        yield Header()
        yield Log()
        yield Hints()

    def on_mount(self) -> None:
        self.query_one(Hints).show("{arrows} PgUp PgDn scroll   Esc back", self.app.glyphs)
        self.query_one(Log).focus()
        self.update_log()
        self.set_interval(0.5, self.update_log)

    def update_log(self) -> None:
        lines = self.installation.log.lines[self.line_count :]
        self.line_count += len(lines)
        self.query_one(Log).write_lines(lines)


class ActionList(PlainOptionList):
    BINDINGS = [
        Binding("pageup", "screen.scroll_page('up')", show=False),
        Binding("pagedown", "screen.scroll_page('down')", show=False),
    ]


class OutcomeScreen(PageScreen):
    BINDINGS = [Binding("l", "open_log", show=False)]

    def __init__(self, installation: Installation, return_code: int) -> None:
        super().__init__()
        self.installation = installation
        self.return_code = return_code

    def create_controls(self) -> Iterable[Widget]:
        failure, success = "The installation failed", "Arch Linux is installed"
        if self.app.is_conversion:
            failure, success = "The encryption stopped", "The system is encrypted"
        yield Static(create_text(failure if self.return_code else success, "bold"))
        yield ActionList(*(create_text(label) for label, _ in self.list_actions()), compact=True, id="actions")

    def create_texts(self) -> Iterable[Widget]:
        log = self.installation.log
        yield Static(create_text(self.installation.read_outcome()), classes="gap", id="outcome")
        if self.return_code:
            last_lines = log.lines[: log.lines.index("==> Failed")] if "==> Failed" in log.lines else log.lines
            last_lines = [line for line in last_lines if line][-OUTPUT_LINE_COUNT:]
            yield Static(create_text("\n".join(last_lines)), classes="gap")

    def list_actions(self) -> list[tuple[str, Callable[[], object]]]:
        leave_action = ("Leave to the shell", lambda: self.app.exit(ExitAction.QUIT))
        if self.return_code:
            return [("Back to the menu, with the same answers", self.return_to_menu), leave_action]
        return [("Restart the computer", lambda: self.app.exit(ExitAction.RESTART)), leave_action]

    def on_mount(self) -> None:
        self.show_hints()

    def show_hints(self) -> None:
        self.query_one(Hints).show("{arrows} choose   Enter do it   PgUp PgDn scroll   l the full log", self.app.glyphs)
        self.query_one("#actions").focus()

    def on_option_list_option_selected(self, event: OptionList.OptionSelected) -> None:
        if not event.option_list.disabled:
            self.list_actions()[event.option_index][1]()

    def action_open_log(self) -> None:
        if not self.query_one("#actions").disabled:
            self.app.push_screen(LogScreen(self.installation))

    def return_to_menu(self) -> None:
        self.query_one("#actions").disabled = True
        self.query_one(Hints).show("Looking at the disks again", self.app.glyphs)
        self.app.return_to_menu(self)

    def show_error(self, error: str) -> None:
        self.query_one("#outcome", Static).update(create_text(error))
        self.query_one("#actions").disabled = False
        self.show_hints()
