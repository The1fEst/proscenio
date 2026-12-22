import asyncio
import io
import subprocess
import sys
import tempfile
import threading
import unittest
from dataclasses import replace
from pathlib import Path

from answers import GIB, Computer, Disk, InstalledSystem, Partition, find_missing_items, format_answers
from backend import BackendError, Installation, LogReader, Step, StepCatalog, clean_line
from catalog import KeymapRow, Layout, Locale, TimeZone

try:
    import menu
    import screens
    import terminal
except ModuleNotFoundError as error:
    if not (error.name or "").startswith(("textual", "rich")):
        raise
    menu = None

US = Layout("us", "", "English (US)")
RU = Layout("ru", "", "Russian", has_latin_letters=False)
DE = Layout("de", "", "German")
COMPUTER = Computer(
    has_tpm=True,
    is_in_setup_mode=True,
    memory_gib=16,
    video_drivers=("amd",),
    disks=(Disk("vda", "Disk [1]", 500 * GIB, 100 * GIB, (Partition("vda1", 400 * GIB, "ntfs, [red]"),)),),
)
INSTALLED_COMPUTER = replace(
    COMPUTER,
    disks=(
        replace(
            COMPUTER.disks[0],
            system=InstalledSystem(
                user_name="bea", space_bytes=499 * GIB, used_bytes=200 * GIB, system_bytes=40 * GIB, swap_gib=16
            ),
        ),
    ),
)
STEPS = StepCatalog(
    [Step("Partitioning the disk"), Step("Installing the desktop")],
    [Step("Making room", "Harmless."), Step("Encrypting the home", "Goes on later.")],
    [Step("Making room", "Stranded.")],
    [Step("Opening the encrypted system", "Goes on later.")],
)
DEADLINE_SECONDS = 10
PANE_COLUMN = 37


class LogReaderTest(unittest.TestCase):
    def test_clean_line(self) -> None:
        self.assertEqual(clean_line("\x1b[1;32m==>\x1b[0m ok\r"), "==> ok")
        self.assertEqual(clean_line("10%\r50%\r100%"), "100%")
        self.assertEqual(clean_line("a\x1b]0;title\x07b\x00c"), "abc")

    def test_partial_lines_wait_for_their_end(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "log"
            log = LogReader(path)
            self.assertEqual(log.read(), [])
            path.write_bytes(b"==> First\nhalf \xc3")
            self.assertEqual(log.read(), ["==> First"])
            with path.open("ab") as file:
                file.write(b"\xbc\n==> Finished\nnote\n")
            self.assertEqual(log.read(), ["half ü", "==> Finished", "note"])
            self.assertEqual((log.titles, log.outcome), (["First", "Finished"], ["note"]))


class FakeBackend:
    def __init__(self, log_path: Path, script: str = "", is_dry_run: bool = False) -> None:
        self.log_path = log_path
        self.script = script
        self.is_dry_run = is_dry_run
        self.network_error = ""
        self.description_error = ""
        self.description_gate = threading.Event()
        self.description_gate.set()
        self.has_no_console = False
        self.should_wait_for_exit = False
        self.computer = COMPUTER
        self.installation_count = 0
        self.keymaps: list[str] = []
        self.received_answers = ""
        self.process: subprocess.Popen | None = None

    async def check_network(self) -> None:
        await asyncio.sleep(0)
        if self.network_error:
            raise BackendError(self.network_error)

    def describe_computer(self) -> Computer:
        self.description_gate.wait(DEADLINE_SECONDS)
        if self.description_error:
            raise BackendError(self.description_error)
        return self.computer

    def load_keymap(self, keymap: str) -> None:
        self.keymaps.append(keymap)
        if self.has_no_console:
            raise BackendError("no console")

    def install(self, answers: str) -> Installation:
        self.received_answers = answers
        self.installation_count += 1
        self.process = subprocess.Popen(
            [sys.executable, "-c", self.script, str(self.log_path)], start_new_session=True
        )
        if self.should_wait_for_exit:
            self.process.wait()
        return Installation(self.process, LogReader(self.log_path), io.BytesIO(b"/mnt is in use."))


@unittest.skipIf(menu is None, "needs python-textual")
class MenuTest(unittest.IsolatedAsyncioTestCase):
    def setUp(self) -> None:
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.backend = FakeBackend(Path(directory.name) / "log")

    def create_app(self, computer: Computer = COMPUTER, glyphs: object = None) -> "menu.InstallerApp":
        catalog = menu.Catalog(
            [US, RU, DE],
            [KeymapRow("ru", ("ru", "us"), ("",))],
            ["us", "de", "ru"],
            [Locale("de_DE.UTF-8", "German, Germany"), Locale("en_US.UTF-8", "American English, United States")],
            [TimeZone("Asia/Tashkent", "Uzbekistan"), TimeZone("Europe/Berlin", "Germany"), TimeZone("UTC", "")],
        )
        return menu.InstallerApp(self.backend, computer, catalog, STEPS, glyphs or terminal.UNICODE_GLYPHS)

    async def open_item(self, pilot, name: str) -> None:
        options = pilot.app.screen.query_one("#items")
        options.highlighted = options.get_option_index(name)
        await pilot.press("enter")
        await pilot.pause()

    async def fill_in(self, pilot) -> None:
        await self.open_item(pilot, "Disk")
        await pilot.press("enter")
        await self.open_item(pilot, "User")
        await pilot.press(*"ann", "enter", *"pw", "enter", *"pw", "enter")

    async def confirm(self, pilot) -> None:
        await self.open_item(pilot, "Install")
        await pilot.press(*pilot.app.answers.recovery_key[-8:], "enter")
        await pilot.pause()
        await pilot.press(*"vda", "enter")
        await pilot.pause()

    def read_screen(self, app) -> str:
        strips = app.screen._compositor.render_strips()
        return "\n".join("".join(segment.text for segment in strip) for strip in strips)

    def read_bars(self, app) -> list[str]:
        bars = []
        for strip in app.screen._compositor.render_strips():
            segments = [segment for segment in strip if segment.style and not segment.style.bgcolor.is_default]
            for segment in segments:
                style = segment.style
                colors = (style.color.number, style.bgcolor.number)
                self.assertEqual((colors, bool(style.bold), bool(style.dim)), ((0, 7), False, False), segment)
            if segments:
                bars.append("".join(segment.text for segment in segments).strip())
        return bars

    async def wait_for_screen(self, pilot, screen_type: type) -> None:
        async with asyncio.timeout(DEADLINE_SECONDS):
            while not isinstance(pilot.app.screen, screen_type):
                await pilot.pause(0.05)

    async def wait_for_text(self, pilot, text: str) -> None:
        async with asyncio.timeout(DEADLINE_SECONDS):
            while text not in self.read_screen(pilot.app):
                await pilot.pause(0.05)

    async def press_while_describing(self, pilot, *keys: str) -> None:
        self.backend.description_gate.clear()
        await pilot.press(*keys)
        self.assertIsInstance(pilot.app.screen, screens.OutcomeScreen)
        self.backend.description_gate.set()

    async def test_every_item_can_be_changed(self) -> None:
        app = self.create_app()
        app.is_console = True
        async with app.run_test(size=(80, 25)) as pilot:
            await pilot.press("slash", "down", "enter", "enter", "ctrl+u", *"german", "enter", "escape")
            self.assertEqual([layout.name for layout in app.answers.layouts], ["us", "de"])
            await pilot.press("enter", "down", "f2", "escape")
            self.assertEqual([layout.name for layout in app.answers.layouts], ["de", "us"])
            self.assertEqual(self.backend.keymaps[-1], "de")
            await self.open_item(pilot, "Language")
            await pilot.press(*"germ", "enter")
            await self.open_item(pilot, "Time zone")
            await pilot.press(*"etc+5", "enter")
            await self.fill_in(pilot)
            await self.open_item(pilot, "System size")
            await pilot.press("up", "enter")
            await self.open_item(pilot, "Swap")
            await pilot.press("down", "enter")
            await self.open_item(pilot, "Root password")
            await pilot.press(*"rp", "enter", *"rp", "enter")
            await self.open_item(pilot, "Host name")
            await pilot.press("ctrl+u", *"pc", "enter")
            await self.open_item(pilot, "Kernel")
            await pilot.press("end", "up", "enter", "end", "enter")
            self.assertEqual(app.answers.kernel.name, "linux-cachyos-lts")
            await self.open_item(pilot, "Kernel")
            for _ in range(2):
                app.screen.query_one("ChoiceEditor OptionList").action_select()
            await pilot.pause()
            self.assertEqual(self.read_bars(app), ["√ linux-cachyos-lts"])
            await pilot.press("escape", "escape")
            await self.open_item(pilot, "Kernel")
            self.assertEqual(self.read_bars(app), ["√ CachyOS kernels ►"])
            await pilot.press("enter")
            await pilot.pause()
            self.assertEqual(self.read_bars(app), ["√ linux-cachyos-lts"])
            self.assertNotIn("linux-zen", self.read_screen(app))
            await pilot.press("escape")
            await pilot.pause()
            self.assertEqual(self.read_bars(app), ["√ CachyOS kernels ►"])
            await pilot.press("up")
            await pilot.pause()
            self.assertIn("Harder to attack", self.read_screen(app))
            await pilot.press("enter")
            await self.open_item(pilot, "Swap")
            self.assertIn("linux-hardened cannot", self.read_screen(app))
            await pilot.press("escape")
            await self.open_item(pilot, "Video drivers")
            await pilot.press(*"virtual", "enter", "escape")
            await self.open_item(pilot, "Secure Boot")
            await pilot.press("down", "enter")
            lines = format_answers(app.answers).splitlines()
            expected_lines = [
                "KEYBOARD_LAYOUTS=de,us",
                "KEYMAP=de",
                "LOCALE=de_DE.UTF-8",
                "TIME_ZONE=Asia/Tashkent",
                "HOST_NAME=pc",
                "USER_NAME=ann",
                "USER_PASSWORD=pw",
                "ROOT_PASSWORD=rp",
                "DISK=vda",
                "SYSTEM_GIB=110",
                "SWAP_GIB=15",
                "KERNEL=linux-hardened",
                "VIDEO_DRIVERS=amd virtual",
                "SECURE_BOOT=no",
            ]
            self.assertEqual([line for line in expected_lines if line not in lines], [])

    async def test_install_waits_for_the_required_items(self) -> None:
        app = self.create_app()
        async with app.run_test(size=(80, 25)) as pilot:
            self.assertIn("2 missing", self.read_screen(app))
            await self.open_item(pilot, "Install")
            self.assertIsInstance(app.screen, screens.MenuScreen)
            await self.open_item(pilot, "System size")
            self.assertIn("Choose the disk first", self.read_screen(app))
            await self.open_item(pilot, "User")
            await pilot.click("#items", offset=(2, 5))
            self.assertIn("Choose the disk first", self.read_screen(app))
            self.assertIs(app.focused, app.screen.query_one("#items"))
            await self.fill_in(pilot)
            self.assertEqual(find_missing_items(app.answers), [])
            self.assertTrue(app.answers.has_secure_boot)
            await self.open_item(pilot, "Install")
            self.assertIsInstance(app.screen, screens.RecoveryKeyScreen)
            await pilot.press(*"wrong", "enter")
            self.assertIsInstance(app.screen, screens.RecoveryKeyScreen)

    async def test_text_is_set_apart_from_the_choices(self) -> None:
        for glyphs, line in ((terminal.UNICODE_GLYPHS, "─"), (terminal.ASCII_GLYPHS, "-")):
            with self.subTest(line=line):
                app = self.create_app(glyphs=glyphs)
                async with app.run_test(size=(80, 25)) as pilot:
                    await self.open_item(pilot, "Secure Boot")
                    rows = [row[PANE_COLUMN:].rstrip() for row in self.read_screen(app).splitlines()[1:]]
                    self.assertEqual(rows[0], f"{glyphs.check} yes, with keys of this computer")
                    self.assertEqual((rows[1].strip(), rows[2], set(rows[3])), ("no", "", {line}))
                    self.assertTrue(rows[4].startswith("Without Secure Boot"), rows[4])

    async def test_cursor_skips_the_gap_before_install(self) -> None:
        app = self.create_app()
        async with app.run_test(size=(80, 25)) as pilot:
            await pilot.press("up")
            self.assertEqual(app.screen.highlighted_item.name, "Install")
            rows = [row[: PANE_COLUMN - 2].strip() for row in self.read_screen(app).splitlines()]
            install_row = next(index for index, row in enumerate(rows) if row.startswith("Install"))
            self.assertEqual(rows[install_row - 1], "")
            await pilot.press("up")
            self.assertEqual(app.screen.highlighted_item.name, "Secure Boot")

    async def test_encryption_decides_about_the_partitions(self) -> None:
        app = self.create_app()
        async with app.run_test(size=(80, 25)) as pilot:
            await self.fill_in(pilot)
            self.assertIn("░ home", app.draw_disk(app.answers.disk_choice, 100, 16).plain)
            app.answers.swap_gib = 7
            await self.open_item(pilot, "Encryption")
            self.assertEqual(self.read_bars(app), ["√ home with your password"])
            await pilot.press("down", "down", "enter")
            self.assertEqual((app.answers.encryption.name, app.answers.system_gib), ("password", 499))
            self.assertNotIn("░ home", app.draw_disk(app.answers.disk_choice, 499, 16).plain)
            await self.open_item(pilot, "System size")
            self.assertIn("the swap share one", self.read_screen(app))
            self.assertNotIn("ESP", self.read_screen(app))
            await self.open_item(pilot, "User")
            await pilot.press("enter", "enter", "enter", *"dp", "enter", *"dp", "enter")
            self.assertIn("ENCRYPTION=password\n", format_answers(app.answers))
            self.assertIn("DISK_PASSWORD=dp\n", format_answers(app.answers))
            await self.open_item(pilot, "Encryption")
            await pilot.press("home", "enter")
            self.assertEqual((app.answers.encryption.name, app.answers.system_gib), ("home", 100))
            self.assertEqual(app.answers.swap_gib, 7)

    async def test_disk_that_is_too_small_for_the_encryption_is_given_up(self) -> None:
        disk = replace(COMPUTER.disks[0], size_bytes=35 * GIB, free_bytes=0)
        app = self.create_app(replace(COMPUTER, has_tpm=True, disks=(disk,)))
        async with app.run_test(size=(80, 25)) as pilot:
            await self.open_item(pilot, "Encryption")
            await pilot.press("down", "enter")
            await self.open_item(pilot, "Disk")
            await pilot.press("enter")
            self.assertEqual((app.answers.disk_choice.disk, app.answers.system_gib), (disk, 34))
            await self.open_item(pilot, "Encryption")
            await pilot.press("home", "enter")
            self.assertIsNone(app.answers.disk_choice)

    async def test_no_encryption_has_no_recovery_key(self) -> None:
        app = self.create_app(replace(COMPUTER, has_tpm=False))
        async with app.run_test(size=(80, 25)) as pilot:
            self.assertEqual(app.answers.encryption.name, "password")
            await self.fill_in(pilot)
            self.assertFalse(app.answers.user_password)
            await pilot.press("escape")
            await self.open_item(pilot, "Encryption")
            self.assertNotIn("itself", self.read_screen(app))
            await pilot.press("end", "enter")
            self.assertEqual(app.answers.encryption.name, "none")
            await self.fill_in(pilot)
            await self.open_item(pilot, "Install")
            self.assertIsInstance(app.screen, screens.SummaryScreen)

    async def test_eac_kernel_keeps_secure_boot_on(self) -> None:
        app = self.create_app(replace(COMPUTER, is_in_setup_mode=False))
        async with app.run_test(size=(80, 25)) as pilot:
            self.assertFalse(app.answers.has_secure_boot)
            await self.open_item(pilot, "Kernel")
            await pilot.press("end", "up", "enter", "down", "enter")
            self.assertEqual(app.answers.kernel.name, "linux-cachyos-eac")
            self.assertTrue(app.answers.has_secure_boot)
            await self.open_item(pilot, "Secure Boot")
            self.assertIn("linux-cachyos-eac needs", self.read_screen(app))
            await pilot.press("down", "enter")
            self.assertTrue(app.answers.has_secure_boot)
            await self.open_item(pilot, "Kernel")
            await pilot.press("home", "enter")
            self.assertFalse(app.answers.has_secure_boot)

    async def test_omarchy_kernel_cannot_hibernate_with_secure_boot(self) -> None:
        app = self.create_app(replace(COMPUTER, is_in_setup_mode=False))
        async with app.run_test(size=(80, 25)) as pilot:
            await self.open_item(pilot, "Kernel")
            await pilot.press("end", "enter", "enter")
            self.assertEqual(app.answers.kernel.name, "linux-omarchy")
            await self.open_item(pilot, "Swap")
            self.assertNotIn("linux-omarchy cannot", self.read_screen(app))
            await pilot.press("escape")
            await self.open_item(pilot, "Secure Boot")
            self.assertIn("hibernate", self.read_screen(app))
            await pilot.press("home", "enter")
            self.assertTrue(app.answers.has_secure_boot)
            await self.open_item(pilot, "Swap")
            self.assertIn("linux-omarchy cannot", self.read_screen(app))

    async def test_eac_kernel_needs_a_tpm(self) -> None:
        app = self.create_app(replace(COMPUTER, has_tpm=False))
        async with app.run_test(size=(80, 25)) as pilot:
            await self.open_item(pilot, "Kernel")
            await pilot.press("end", "up", "enter", "down", "enter")
            await pilot.pause()
            self.assertEqual(app.answers.kernel.name, "linux")
            self.assertIn("It cannot be chosen", self.read_screen(app))

    async def test_wrong_input_is_refused(self) -> None:
        app = self.create_app()
        async with app.run_test(size=(80, 25)) as pilot:
            await self.open_item(pilot, "User")
            await pilot.press(*"ann", "enter", *"one", "enter", *"two", "enter")
            self.assertIn("The two passwords differ", self.read_screen(app))
            await pilot.press("escape")
            self.assertEqual(app.answers.user_name, "")
            await self.open_item(pilot, "Root password")
            await pilot.press(*"one", "enter", "enter")
            self.assertIn("The two passwords differ", self.read_screen(app))
            await pilot.press(*"one", "shift+tab", "ctrl+u", "enter", "enter")
            self.assertIn("The two passwords differ", self.read_screen(app))
            await pilot.press("ctrl+u", "enter")
            self.assertEqual(app.answers.root_password, "")
            self.assertIn("Root password locked", self.read_screen(app))
            await self.open_item(pilot, "Disk")
            await pilot.press("enter")
            await self.open_item(pilot, "System size")
            await pilot.press("ctrl+u", *"9999", "enter")
            self.assertIn("46 to 489 GiB", self.read_screen(app))
            self.assertEqual(app.answers.system_gib, 100)

    async def test_applications_are_checked_in_lists(self) -> None:
        app = self.create_app()
        async with app.run_test(size=(80, 25)) as pilot:
            self.assertEqual(app.answers.applications, ["bluetooth", "print", "firewall"])
            await self.open_item(pilot, "Applications")
            self.assertEqual(self.read_bars(app), ["[x] Bluetooth"])
            await pilot.press("enter", "down")
            self.assertEqual(app.answers.applications, ["print", "firewall"])
            self.assertEqual(self.read_bars(app), ["[x] Print service"])
            self.assertIn("CUPS, and a program", self.read_screen(app))
            await pilot.press("up", "enter", "end")
            self.assertEqual(app.answers.applications, ["bluetooth", "print", "firewall"])
            self.assertEqual(self.read_bars(app), ["Additional fonts ►"])
            await pilot.press("enter", "down", "enter", "enter")
            self.assertEqual(app.answers.fonts, [])
            await pilot.press("end", "enter")
            self.assertEqual(app.answers.fonts, ["ttf-dejavu"])
            self.assertEqual(self.read_bars(app), ["[x] ttf-dejavu"])
            await pilot.press("escape")
            self.assertEqual(self.read_bars(app), ["Additional fonts ►"])
            await pilot.press("escape")
            await pilot.pause()
            self.assertIsInstance(app.screen, screens.MenuScreen)
            self.assertIn("all, 1 font", self.read_screen(app))
            self.assertIn("PipeWire", self.read_screen(app))
            self.assertEqual(app.answers.applications, ["bluetooth", "print", "firewall"])
            self.assertEqual(app.answers.fonts, ["ttf-dejavu"])

    async def test_dotfiles_are_none_unless_chosen(self) -> None:
        app = self.create_app()
        async with app.run_test(size=(80, 25)) as pilot:
            self.assertEqual(app.answers.dotfiles, "none")
            await self.open_item(pilot, "Dotfiles")
            self.assertEqual(self.read_bars(app), ["√ none"])
            await pilot.press("down")
            await pilot.pause()
            self.assertIn("./install.sh update", self.read_screen(app))
            await pilot.press("enter")
            await pilot.pause()
            self.assertEqual(app.answers.dotfiles, "hypr-dots")
            self.assertIsInstance(app.screen, screens.MenuScreen)

    async def test_summary_names_what_is_erased(self) -> None:
        self.backend.is_dry_run = True
        app = self.create_app()
        async with app.run_test(size=(80, 25)) as pilot:
            await self.fill_in(pilot)
            await self.open_item(pilot, "Install")
            await pilot.press(*app.answers.recovery_key[-8:], "enter")
            await pilot.pause()
            text = self.read_screen(app)
            self.assertRegex(text, r"─{40,}\s+Everything on vda is erased:")
            self.assertIn("ntfs, [red]", text)
            self.assertNotIn("pw", text)
            await pilot.press(*"yes", "enter")
            self.assertIsInstance(app.screen, screens.SummaryScreen)
            await pilot.press("ctrl+u", *"vda", "enter")
        self.assertEqual(app.return_value, screens.ExitAction.PRINT_COMMANDS)

    async def test_without_a_tpm(self) -> None:
        app = self.create_app(Computer(disks=COMPUTER.disks))
        async with app.run_test(size=(80, 25)) as pilot:
            await self.open_item(pilot, "Disk")
            await pilot.press("enter")
            await self.open_item(pilot, "System size")
            self.assertIn("the swap share one", self.read_screen(app))
            await self.open_item(pilot, "User")
            await pilot.press(*"ann", "enter", *"pw", "enter", *"pw", "enter", *"dp", "enter", *"dp", "enter")
            self.assertEqual((app.answers.user_password, app.answers.disk_password), ("pw", "dp"))

    async def test_successful_installation(self) -> None:
        self.backend.script = """
import sys
lines = ["==> Partitioning the disk", "==> Finished", "Keep the key", *["note"] * 30, "The last note", ""]
open(sys.argv[1], "w").write("\\n".join(lines))
"""
        app = self.create_app()
        async with app.run_test(size=(80, 25)) as pilot:
            await self.fill_in(pilot)
            await self.confirm(pilot)
            await self.wait_for_screen(pilot, screens.OutcomeScreen)
            await pilot.pause()
            self.assertIn("USER_PASSWORD=pw\n", self.backend.received_answers)
            self.assertIn("Keep the key", self.read_screen(app))
            await pilot.press("pagedown", "pagedown", "pagedown")
            await self.wait_for_text(pilot, "The last note")
            await pilot.press("l", "escape", "enter")
        self.assertEqual(app.return_value, screens.ExitAction.RESTART)

    async def test_interrupted_installation(self) -> None:
        self.backend.script = """
import signal, sys
log = open(sys.argv[1], "w", buffering=1)
def stop(*_):
    log.write("\\n==> Failed\\nThe installation failed at this step: Partitioning the disk\\n")
    sys.exit(1)
signal.signal(signal.SIGINT, stop)
log.write("==> Partitioning the disk\\nsome [output]\\n")
signal.pause()
"""
        app = self.create_app()
        async with app.run_test(size=(80, 25)) as pilot:
            await self.fill_in(pilot)
            await self.confirm(pilot)
            self.addCleanup(self.backend.process.wait)
            await self.wait_for_text(pilot, "some [output]")
            await pilot.press("ctrl+c")
            self.assertIn("Ctrl+C again", self.read_screen(app))
            self.assertIsNone(self.backend.process.poll())
            await pilot.press("ctrl+c")
            await self.wait_for_screen(pilot, screens.OutcomeScreen)
            await pilot.pause()
            self.assertIn("failed at this step: Partitioning the disk", self.read_screen(app))
            self.assertEqual(app.installation_code, 1)
            await pilot.press("enter")
            await self.wait_for_screen(pilot, screens.MenuScreen)
            self.assertEqual(app.answers.user_name, "ann")

    async def test_failure_before_the_log(self) -> None:
        self.backend.script = "raise SystemExit(1)"
        self.backend.should_wait_for_exit = True
        self.backend.description_error = "/mnt is still in use."
        app = self.create_app()
        async with app.run_test(size=(80, 25)) as pilot:
            await self.fill_in(pilot)
            await self.confirm(pilot)
            app.start_installation()
            self.assertEqual(self.backend.installation_count, 1)
            await self.wait_for_screen(pilot, screens.OutcomeScreen)
            await self.wait_for_text(pilot, "/mnt is in use.")
            await self.press_while_describing(pilot, "enter", "enter", "l")
            await self.wait_for_text(pilot, "/mnt is still in use.")
            self.backend.description_error = ""
            self.backend.computer = replace(COMPUTER, disks=(replace(COMPUTER.disks[0], size_bytes=60 * GIB),))
            await self.press_while_describing(pilot, "enter", "enter", "l")
            await self.wait_for_screen(pilot, screens.MenuScreen)
            await pilot.pause()
            self.assertIsInstance(app.screen, screens.MenuScreen)
            self.assertEqual((app.answers.system_gib, app.answers.swap_gib), (30, 0))

    async def test_encryption_in_place(self) -> None:
        self.backend.network_error = "There is no network."
        self.backend.script = """
import signal, sys
open(sys.argv[1], "w").write("==> Making room\\n==> Encrypting the home\\n")
signal.pause()
"""
        app = self.create_app(INSTALLED_COMPUTER)
        async with app.run_test(size=(80, 25)) as pilot:
            await self.open_item(pilot, "Disk")
            self.assertIn("vda  encrypt in place, 500 GiB", self.read_screen(app))
            await pilot.press("enter")
            self.assertEqual((app.answers.system_gib, app.answers.swap_gib), (70, 16))
            self.assertFalse(app.answers.has_secure_boot)
            await self.open_item(pilot, "System size")
            await pilot.press("ctrl+u", *"61", "enter")
            self.assertIn("62 to 283 GiB", self.read_screen(app))
            await pilot.press("ctrl+u", *"80", "enter")
            await self.open_item(pilot, "Secure Boot")
            self.assertIn("It needs a package", self.read_screen(app))
            await pilot.press("escape")
            await self.open_item(pilot, "User")
            self.assertIn("The password of bea", self.read_screen(app))
            await pilot.press(*"pw", "enter")
            await self.open_item(pilot, "Encrypt")
            self.assertIsInstance(app.screen, screens.RecoveryKeyScreen)
            await pilot.press(*app.answers.recovery_key[-8:], "enter")
            await pilot.pause()
            self.assertIn("Copy the files you cannot lose to another disk first", self.read_screen(app))
            self.assertIn("there is no way", self.read_screen(app))
            await pilot.press(*"yes", "enter")
            self.assertIsInstance(app.screen, screens.SummaryScreen)
            await pilot.press("ctrl+u", *"vda", "enter")
            await self.wait_for_text(pilot, "►  Encrypting the home")
            self.addCleanup(self.backend.process.wait)
            self.addCleanup(self.backend.process.terminate)
            self.assertIn("Goes on later.", self.read_screen(app))
            self.assertNotIn("Harmless.", self.read_screen(app))
            self.assertEqual(
                self.backend.received_answers.splitlines(),
                [
                    "DISK=vda",
                    "DISK_SPACE=installed",
                    "SYSTEM_GIB=80",
                    "SWAP_GIB=16",
                    "USER_PASSWORD=pw",
                    "SECURE_BOOT=no",
                    f"RECOVERY_KEY={app.answers.recovery_key}",
                ],
            )

    async def test_interrupted_encryption_goes_on_with_the_recovery_key(self) -> None:
        system = InstalledSystem(is_started=True)
        disk = replace(COMPUTER.disks[0], system=system)
        app = self.create_app(replace(COMPUTER, disks=(disk,)))
        recovery_key = "-".join(["cbdefghi"] * 8)
        async with app.run_test(size=(80, 25)) as pilot:
            await self.open_item(pilot, "Disk")
            await pilot.press("enter")
            self.assertNotIn("Secure Boot", [item.name for item in app.screen.items])
            self.assertNotIn("─", self.read_screen(app))
            self.assertEqual(find_missing_items(app.answers), ["Recovery key", "User"])
            await self.open_item(pilot, "Recovery key")
            await pilot.press(*"cbdefghi", "enter")
            self.assertEqual(app.answers.recovery_key, "")
            await pilot.press("ctrl+u", *recovery_key, "enter")
            await self.open_item(pilot, "User")
            await pilot.press(*"pw", "enter")
            await self.open_item(pilot, "Go on")
            self.assertIsInstance(app.screen, screens.SummaryScreen)
            self.assertIn(f"RECOVERY_KEY={recovery_key}\n", format_answers(app.answers))
            self.assertEqual(app.list_steps(), STEPS.resumption)
            await pilot.press("escape")
            await self.open_item(pilot, "Disk")
            await pilot.press("down", "enter")
            self.assertNotIn(app.answers.recovery_key, ("", recovery_key))
            self.assertEqual(app.answers.user_password, "")

    async def test_unsupported_system_is_explained(self) -> None:
        disk = replace(COMPUTER.disks[0], system=InstalledSystem(reason="It has three users."))
        app = self.create_app(replace(COMPUTER, disks=(disk,)))
        async with app.run_test(size=(80, 25)) as pilot:
            await self.open_item(pilot, "Disk")
            self.assertIn("It has three users.", self.read_screen(app))
            await pilot.press("enter")
            self.assertIsNone(app.answers.disk_choice)

    async def test_keyboard_limits(self) -> None:
        self.backend.has_no_console = True
        app = self.create_app()
        app.is_console = True
        app.answers.layouts = [US, RU, Layout("it", "", "Italian"), Layout("fr", "", "French")]
        async with app.run_test(size=(80, 25)) as pilot:
            await pilot.press("enter", *"german", "enter")
            self.assertEqual(len(app.answers.layouts), 4)
            self.assertIn("4 layouts at most", self.read_screen(app))
            await pilot.press("f2")
            self.assertEqual(len(app.answers.layouts), 4)
            await pilot.press("ctrl+u", *"russian", "enter", "escape")
            self.assertEqual(len(app.answers.layouts), 3)
            self.assertFalse(app.is_console)

    async def test_network_error_is_shown_at_install(self) -> None:
        self.backend.network_error = "There is no network."
        app = self.create_app()
        async with app.run_test(size=(80, 25)) as pilot:
            async with asyncio.timeout(DEADLINE_SECONDS):
                while not app.network_error:
                    await pilot.pause(0.05)
            await self.fill_in(pilot)
            options = app.screen.query_one("#items")
            options.highlighted = options.get_option_index("Install")
            await pilot.pause()
            self.assertIn("There is no network.", self.read_screen(app))
            self.backend.network_error = ""
            await pilot.press("enter")
            await self.wait_for_text(pilot, "net √")
            self.assertIsInstance(app.screen, screens.MenuScreen)
            await pilot.press("enter")
            await self.wait_for_screen(pilot, screens.RecoveryKeyScreen)

    async def test_ascii_glyphs(self) -> None:
        app = self.create_app(glyphs=terminal.ASCII_GLYPHS)
        async with app.run_test(size=(80, 25)) as pilot:
            await self.fill_in(pilot)
            await self.open_item(pilot, "User")
            self.assertTrue(self.read_screen(app).isascii(), self.read_screen(app))
            self.assertIn("**", self.read_screen(app))

    async def test_colors_of_the_console(self) -> None:
        app = self.create_app()
        async with app.run_test(size=(80, 25)) as pilot:
            options = app.screen.query_one("#items")
            options.highlighted = options.get_option_index("Disk")
            await pilot.pause()
            self.assertEqual(self.read_bars(app), ["Disk          required"])
            await self.open_item(pilot, "Keyboard")
            self.assertIn("1 English (US), us", self.read_bars(app))
            await pilot.press("down")
            self.assertIn("Russian, ru", self.read_bars(app))
            await pilot.press("escape")
            await self.open_item(pilot, "Disk")
            self.assertEqual(self.read_bars(app), ["vda  whole disk, 500 GiB  Disk [1]"])
            await pilot.press("enter")
            await self.open_item(pilot, "Swap")
            await pilot.press("shift+home")
            self.assertEqual(self.read_bars(app), ["16"])
            await pilot.press("backspace")
            self.assertRegex(self.read_screen(app), r"\[ +\]")


if __name__ == "__main__":
    unittest.main()
