import re
from dataclasses import dataclass
from datetime import datetime, timedelta
from pathlib import Path
from zoneinfo import ZoneInfo

OFFSET_PATTERN = re.compile(r"(etc/gmt|etc/?|utc|gmt)?\s*([+-])\s*(\d{1,2})(?::?([0-5]\d))?")


@dataclass(frozen=True)
class Layout:
    name: str
    variant: str
    description: str
    has_latin_letters: bool = True

    @property
    def label(self) -> str:
        return f"{self.name} ({self.variant})" if self.variant else self.name


@dataclass(frozen=True)
class KeymapRow:
    keymap: str
    layouts: tuple[str, ...]
    variants: tuple[str, ...]


@dataclass(frozen=True)
class Locale:
    name: str
    description: str


@dataclass(frozen=True)
class TimeZone:
    name: str
    country: str

    def find_offset(self, moment: datetime) -> timedelta:
        return moment.astimezone(ZoneInfo(self.name)).utcoffset() or timedelta()


def matches(query: str, *texts: str) -> bool:
    text = " ".join(texts).casefold().replace("_", " ")
    return all(word in text for word in query.casefold().replace("_", " ").split())


def parse_layouts(text: str) -> list[Layout]:
    layouts = []
    for line in text.splitlines():
        name, variant, description, script = line.split("\t")
        layouts.append(Layout(name, variant, description, script == "latin"))
    return sorted(layouts, key=lambda layout: (bool(layout.variant), layout.description))


def search_layouts(layouts: list[Layout], query: str) -> list[Layout]:
    matching_layouts = [
        layout for layout in layouts if matches(query, layout.name, layout.variant, layout.description)
    ]
    return sorted(matching_layouts, key=lambda layout: layout.name != query.strip().casefold())


def parse_keymap_rows(text: str) -> list[KeymapRow]:
    rows = []
    for line in text.splitlines():
        fields = line.split()
        if len(fields) >= 4 and not line.startswith("#"):
            variants = "" if fields[3] == "-" else fields[3]
            rows.append(KeymapRow(fields[0], tuple(fields[1].split(",")), tuple(variants.split(","))))
    return rows


def find_console_keymap(layout: Layout, rows: list[KeymapRow], keymaps: list[str]) -> tuple[str, bool]:
    """Returns the keymap and whether it has the same keys as the layout."""
    candidates = [
        row.keymap
        for row in sorted(rows, key=lambda row: (len(row.layouts), row.keymap != layout.name))
        if (row.layouts[0], row.variants[0]) == (layout.name, layout.variant)
    ]
    if layout.variant:
        candidates += [f"{layout.name}-{layout.variant}", f"{layout.variant}-{layout.name}"]
        if layout.name == "us":
            candidates.append(layout.variant)
    else:
        candidates.append(layout.name)
    for keymap in candidates:
        if keymap in keymaps:
            return keymap, True
    if layout.variant:
        return find_console_keymap(Layout(layout.name, "", ""), rows, keymaps)[0], False
    return "us", False


def read_locales(supported_locales: Path, source_directory: Path) -> list[Locale]:
    locales = []
    for line in supported_locales.read_text().splitlines():
        name, _, charset = line.partition(" ")
        if charset != "UTF-8":
            continue
        source = source_directory / re.sub(r"\.UTF-8(?=@|$)", "", name)
        text = source.read_text(errors="replace") if source.exists() else ""
        names = dict(re.findall(r'^(language|territory)\s+"(.+)"', text, re.MULTILINE))
        locales.append(Locale(name, ", ".join(names[key] for key in ("language", "territory") if key in names)))
    return sorted(locales, key=lambda locale: (locale.description or locale.name, locale.name))


def search_locales(locales: list[Locale], query: str) -> list[Locale]:
    return [locale for locale in locales if matches(query, locale.name, locale.description)]


def read_time_zones(directory: Path) -> list[TimeZone]:
    countries = dict(
        line.split("\t", 1)
        for line in (directory / "iso3166.tab").read_text().splitlines()
        if line and not line.startswith("#")
    )
    zones = [TimeZone("UTC", "")]
    for line in (directory / "zone.tab").read_text().splitlines():
        if line and not line.startswith("#"):
            fields = line.split("\t")
            zones.append(TimeZone(fields[2], countries.get(fields[0], "")))
    return sorted(zones, key=lambda zone: zone.name)


def parse_offset(query: str) -> timedelta | None:
    match = OFFSET_PATTERN.fullmatch(query.strip().casefold())
    if not match:
        return None
    prefix, sign, hours, minutes = match.groups()
    offset = timedelta(hours=int(hours), minutes=int(minutes or 0))
    # The sign of the Etc/GMT names is the opposite of the usual one: Etc/GMT-5 is UTC+5.
    is_negative = (sign == "-") != (prefix == "etc/gmt")
    return -offset if is_negative else offset


def format_offset(offset: timedelta) -> str:
    minutes = int(offset.total_seconds()) // 60
    return f"{'-' if minutes < 0 else '+'}{abs(minutes) // 60:02}:{abs(minutes) % 60:02}"


def search_time_zones(zones: list[TimeZone], query: str, moment: datetime) -> list[TimeZone]:
    offset = parse_offset(query)
    if offset is not None:
        return [zone for zone in zones if zone.find_offset(moment) == offset]
    return [zone for zone in zones if matches(query, zone.name, zone.country)]
