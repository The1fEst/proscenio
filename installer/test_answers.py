import json
import subprocess
import unittest
from dataclasses import asdict
from pathlib import Path

from answers import (
    APPLICATIONS,
    DOTFILES,
    ENCRYPTIONS,
    FONTS,
    GIB,
    HOME_ENCRYPTION,
    KERNELS,
    PASSWORD_ENCRYPTION,
    Answers,
    Computer,
    Disk,
    DiskChoice,
    InstalledSystem,
    Partition,
    arrange_layouts,
    check_host_name,
    check_password,
    check_user_name,
    choose_default_sizes,
    create_recovery_key,
    draw_bar,
    find_missing_items,
    find_system_range,
    format_answers,
    list_disk_choices,
    list_encryptions,
    parse_computer,
)
from catalog import Layout

DIRECTORY = Path(__file__).resolve().parent
US = Layout("us", "", "English (US)")
DE = Layout("de", "", "German")
RU = Layout("ru", "", "Russian", has_latin_letters=False)


class SizeTest(unittest.TestCase):
    def test_default_sizes(self) -> None:
        cases = [
            ((40, 16, HOME_ENCRYPTION), (30, 0)),
            ((59, 16, HOME_ENCRYPTION), (30, 0)),
            ((120, 16, HOME_ENCRYPTION), (60, 15)),
            ((499, 16, HOME_ENCRYPTION), (100, 16)),
            ((499, 64, HOME_ENCRYPTION), (100, 25)),
            ((30, 16, PASSWORD_ENCRYPTION), (30, 0)),
            ((499, 16, PASSWORD_ENCRYPTION), (499, 16)),
        ]
        for (volume_gib, memory_gib, encryption), sizes in cases:
            with self.subTest(volume_gib=volume_gib, encryption=encryption.name):
                self.assertEqual(choose_default_sizes(volume_gib, memory_gib, encryption), sizes)
                self.assertIn(sizes[0], find_system_range(volume_gib, sizes[1], encryption))

    def test_bar_follows_the_sizes(self) -> None:
        self.assertEqual(draw_bar([("ESP", 1), ("system", 100), ("home", 100)], 20, "#=."), "#=========..........")
        self.assertEqual(draw_bar([("ESP", 1), ("system", 10), ("home", 9000)], 10, "#=."), "#=........")
        self.assertEqual(draw_bar([("ESP", 1), ("system", 9000), ("home", 10)], 10, "#=."), "#========.")


class ComputerTest(unittest.TestCase):
    LSBLK = json.dumps(
        {
            "blockdevices": [
                {
                    "name": "sda",
                    "model": "Disk ",
                    "size": 500 * GIB,
                    "fstype": None,
                    "children": [
                        {"name": "sda1", "size": 100 * GIB, "fstype": "ntfs", "label": "Windows", "partlabel": None}
                    ],
                },
                {"name": "sdb", "model": None, "size": 35 * GIB, "fstype": "ext4", "label": None, "partlabel": None},
                {"name": "sdc", "model": None, "size": 9 * GIB, "fstype": None, "label": None, "partlabel": None},
            ]
        }
    )
    DESCRIPTION = (
        "tpm\t{}\nsetup_mode\tno\naccount_names\troot git\nvideo_drivers\tamd nvidia\n"
        f"disk\tsda\t{{}}\ndisk\tsdb\t0\n"
    )

    def parse(self, tpm: str, free_gib: int) -> Computer:
        return parse_computer(self.DESCRIPTION.format(tpm, free_gib * GIB), self.LSBLK, "MemTotal: 16000000 kB\n")

    def test_parse(self) -> None:
        self.assertEqual(
            self.parse("yes", 200),
            Computer(
                True,
                False,
                16,
                ("root", "git"),
                ("amd", "nvidia"),
                (
                    Disk("sda", "Disk", 500 * GIB, 200 * GIB, (Partition("sda1", 100 * GIB, "ntfs, Windows"),)),
                    Disk("sdb", "", 35 * GIB, 0, (Partition("sdb", 35 * GIB, "ext4"),)),
                ),
            ),
        )

    def test_installed_systems(self) -> None:
        interrupted_system = InstalledSystem(is_started=True)
        installed_system = InstalledSystem(user_name="bea", space_bytes=500 * GIB)
        for system, tpm, expected_system in (
            (installed_system, "yes", installed_system),
            (installed_system, "no", InstalledSystem(reason="The encryption in place needs a TPM 2.")),
            (interrupted_system, "no", interrupted_system),
        ):
            with self.subTest(tpm=tpm, is_started=system.is_started):
                description = self.DESCRIPTION.format(tpm, 0) + f"system\tsda\t{json.dumps(asdict(system))}\n"
                computer = parse_computer(description, self.LSBLK, "MemTotal: 16000000 kB\n")
                self.assertEqual([disk.system for disk in computer.disks], [expected_system, None])

    def test_only_spaces_that_are_large_enough_are_offered(self) -> None:
        cases = [
            (HOME_ENCRYPTION, 41, [("sda", True), ("sda", False)]),
            (HOME_ENCRYPTION, 40, [("sda", True)]),
            (PASSWORD_ENCRYPTION, 31, [("sda", True), ("sda", False), ("sdb", True)]),
        ]
        for encryption, free_gib, expected_choices in cases:
            with self.subTest(encryption=encryption.name, free_gib=free_gib):
                choices = list_disk_choices(self.parse("yes", free_gib), encryption)
                self.assertEqual([(choice.disk.name, choice.is_whole) for choice in choices], expected_choices)


class AnswersTest(unittest.TestCase):
    def test_checks(self) -> None:
        self.assertEqual(check_user_name("ann", ("root",)), "")
        self.assertEqual(check_host_name("my-pc"), "")
        self.assertEqual(check_password("a b", "a b"), "")
        for error in (
            check_user_name("Ann", ()),
            check_user_name("root", ("root",)),
            check_user_name("", ()),
            check_host_name("a_b"),
            check_password("", ""),
            check_password("a", "b"),
            check_password("a\tb", "a\tb"),
        ):
            self.assertNotEqual(error, "")

    def test_first_layout_has_latin_letters(self) -> None:
        self.assertEqual(arrange_layouts([DE, RU]), [DE, RU])
        self.assertEqual(arrange_layouts([RU, DE]), [DE, RU])
        self.assertEqual(arrange_layouts([RU]), [US, RU])

    def test_recovery_key(self) -> None:
        self.assertRegex(create_recovery_key(), r"^([cbdefghijklnrtuv]{8}-){7}[cbdefghijklnrtuv]{8}$")

    def test_format(self) -> None:
        answers = Answers(layouts=[US, Layout("ru", "phonetic", "")], video_drivers=["virtual"])
        self.assertEqual(find_missing_items(answers), ["Disk", "User"])
        answers.user_name = "ann"
        answers.user_password = "a=b"
        answers.disk_choice = DiskChoice(Disk("vda", "", 100 * GIB, 0, ()), is_whole=True)
        self.assertEqual(find_missing_items(answers), [])
        lines = format_answers(answers).splitlines()
        for line in ("KEYBOARD_LAYOUTS=us,ru", "KEYBOARD_VARIANTS=,phonetic", "USER_PASSWORD=a=b", "DISK=vda"):
            self.assertIn(line, lines)
        self.assertIn("ENCRYPTION=home", lines)
        self.assertIn("KERNEL=linux", lines)
        self.assertIn("APPLICATIONS=bluetooth print firewall", lines)
        self.assertIn("FONTS=", lines)
        self.assertIn("DOTFILES=none", lines)
        answers.applications, answers.fonts = ["print"], ["ttf-liberation", "ttf-dejavu"]
        lines = format_answers(answers).splitlines()
        self.assertIn("APPLICATIONS=print", lines)
        self.assertIn("FONTS=ttf-liberation ttf-dejavu", lines)

    def test_encryptions_without_a_tpm(self) -> None:
        self.assertEqual([encryption.name for encryption in list_encryptions(has_tpm=False)], ["password", "none"])
        self.assertEqual(list_encryptions(has_tpm=True), list(ENCRYPTIONS))

    def test_choices_are_those_of_the_installer(self) -> None:
        for array, names in (
            ("SUPPORTED_KERNELS", [kernel.name for kernel in KERNELS]),
            ("SUPPORTED_ENCRYPTIONS", [encryption.name for encryption in ENCRYPTIONS]),
            ("SUPPORTED_APPLICATIONS", list(APPLICATIONS)),
            ("SUPPORTED_FONTS", list(FONTS)),
            ("SUPPORTED_DOTFILES", list(DOTFILES)),
        ):
            with self.subTest(array=array):
                script = f'source "$1"; printf "%s\\n" "${{{array}[@]}}"'
                result = subprocess.run(
                    ["bash", "-c", script, "test", DIRECTORY / "answers.sh"],
                    capture_output=True,
                    text=True,
                    check=True,
                )
                self.assertEqual(result.stdout.splitlines(), names)


if __name__ == "__main__":
    unittest.main()
