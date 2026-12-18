import unittest
from datetime import UTC, datetime, timedelta
from pathlib import Path

from catalog import (
    Layout,
    TimeZone,
    find_console_keymap,
    format_offset,
    parse_keymap_rows,
    parse_layouts,
    parse_offset,
    search_layouts,
    search_time_zones,
)

DIRECTORY = Path(__file__).resolve().parent
KEYMAP_ROWS = parse_keymap_rows("""# comment
cz-us-qwertz\tcz,us\tpc105\t-\tterminate:ctrl_alt_bksp
de-latin1-nodeadkeys\tde\tpc105\tnodeadkeys\tterminate:ctrl_alt_bksp
ru\tru,us\tpc105\t-\tterminate:ctrl_alt_bksp
uk\tgb\tpc105\t-\tterminate:ctrl_alt_bksp
""")
KEYMAPS = ["colemak", "cz", "cz-us-qwertz", "de", "de-latin1-nodeadkeys", "fr", "fr-bepo", "ru", "uk", "us"]
TIME_ZONES = [
    TimeZone("America/New_York", "United States"),
    TimeZone("Asia/Kolkata", "India"),
    TimeZone("Asia/Tashkent", "Uzbekistan"),
    TimeZone("Europe/Berlin", "Germany"),
    TimeZone("UTC", ""),
]


class TimeZoneTest(unittest.TestCase):
    def test_offsets(self) -> None:
        cases = {
            "+5": 5,
            "UTC+5": 5,
            "gmt +5": 5,
            "etc+5": 5,
            "Etc/GMT-5": 5,
            "Etc/GMT+5": -5,
            "-3:30": -3.5,
            "+0530": 5.5,
        }
        for query, hours in cases.items():
            with self.subTest(query=query):
                self.assertEqual(parse_offset(query), timedelta(hours=hours))
        for query in ("", "5", "berlin", "+5:99"):
            with self.subTest(query=query):
                self.assertIsNone(parse_offset(query))

    def test_search(self) -> None:
        winter = datetime(2026, 1, 1, tzinfo=UTC)
        summer = datetime(2026, 7, 1, tzinfo=UTC)
        cases = [
            ("+5", winter, ["Asia/Tashkent"]),
            ("utc+5:30", winter, ["Asia/Kolkata"]),
            ("+2", winter, []),
            ("+2", summer, ["Europe/Berlin"]),
            ("new york", winter, ["America/New_York"]),
            ("germany", winter, ["Europe/Berlin"]),
            ("asia", winter, ["Asia/Kolkata", "Asia/Tashkent"]),
        ]
        for query, moment, names in cases:
            with self.subTest(query=query, moment=moment):
                self.assertEqual([zone.name for zone in search_time_zones(TIME_ZONES, query, moment)], names)

    def test_format(self) -> None:
        self.assertEqual(format_offset(timedelta(hours=5, minutes=30)), "+05:30")
        self.assertEqual(format_offset(timedelta(hours=-3.5)), "-03:30")


class LayoutTest(unittest.TestCase):
    def test_console_keymap(self) -> None:
        cases = [
            (("us", ""), ("us", True)),
            (("us", "colemak"), ("colemak", True)),
            (("us", "dvp"), ("us", False)),
            (("cz", ""), ("cz-us-qwertz", True)),
            (("de", "nodeadkeys"), ("de-latin1-nodeadkeys", True)),
            (("de", "neo"), ("de", False)),
            (("fr", "bepo"), ("fr-bepo", True)),
            (("gb", ""), ("uk", True)),
            (("vn", ""), ("us", False)),
        ]
        for layout, expected_result in cases:
            with self.subTest(layout=layout):
                self.assertEqual(find_console_keymap(Layout(*layout, ""), KEYMAP_ROWS, KEYMAPS), expected_result)

    def test_packaged_layouts(self) -> None:
        layouts = parse_layouts((DIRECTORY / "xkb-layouts.tsv").read_text())
        self.assertEqual(search_layouts(layouts, "ru")[0], Layout("ru", "", "Russian", has_latin_letters=False))
        self.assertEqual(search_layouts(layouts, "german switz")[0].name, "ch")
        latin_names = {layout.label for layout in layouts if layout.has_latin_letters}
        self.assertTrue({"us", "de", "fr", "tr", "pl", "rs (latin)"} <= latin_names)
        self.assertFalse({"ru", "ua", "gr", "il", "ara", "rs", "az (cyrillic)", "us (rus)"} & latin_names)


if __name__ == "__main__":
    unittest.main()
