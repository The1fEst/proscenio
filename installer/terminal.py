from collections.abc import Iterable, Iterator
from dataclasses import dataclass

from rich.segment import Segment
from rich.style import Style
from rich.text import Text
from textual.containers import Horizontal
from textual.scrollbar import ScrollBarRender
from textual.strip import Strip
from textual.widget import Widget
from textual.widgets import Input, OptionList, Rule, Static

import answers as rules


@dataclass(frozen=True)
class Glyphs:
    check: str
    pointer: str
    separator: str
    vertical_arrows: str
    bar: str
    rule_style: str


UNICODE_GLYPHS = Glyphs("√", "►", "·", "↑↓", "█▒░", "solid")
ASCII_GLYPHS = Glyphs("ok", ">", "-", "Up/Down", "#=.", "ascii")

# The Linux console draws bold black and dim black as dark gray, which is hard to read on the gray of a bar.
BAR_STYLE = Style(color="color(0)", bgcolor="color(7)", bold=False, dim=False)


class PlainScrollBarRender(ScrollBarRender):
    # The font of the Linux console lacks the eighth blocks that the default one draws.
    VERTICAL_BARS = [" "]
    HORIZONTAL_BARS = [" "]


def create_text(text: str, style: str = "") -> Text:
    return Text(text, style=style)


def arrange_parts(controls: Iterable[Widget], texts: Iterable[Widget], glyphs: Glyphs) -> Iterator[Widget]:
    controls, texts = list(controls), list(texts)
    yield from controls
    if controls and texts:
        yield Rule(line_style=glyphs.rule_style)
    yield from texts


def format_option(label: str, is_set: bool, glyphs: Glyphs) -> str:
    marker = glyphs.check if is_set else ""
    return f"{marker:<{len(glyphs.check)}} {label}"


def format_bytes(size: int) -> str:
    if size >= rules.GIB:
        return f"{size // rules.GIB} GiB"
    return f"{size // 1024**2} MiB"


def flatten_bars(strip: Strip) -> Strip:
    segments = [
        Segment(segment.text, segment.style + BAR_STYLE)
        if segment.style and segment.style.bgcolor == BAR_STYLE.bgcolor
        else segment
        for segment in strip
    ]
    return Strip(segments, strip.cell_length)


class PlainInput(Input):
    def render_line(self, y: int) -> Strip:
        return flatten_bars(super().render_line(y))

    @property
    def _value(self) -> Text:
        if self.password and self.app.glyphs is ASCII_GLYPHS:
            return Text("*" * len(self.value), no_wrap=True, overflow="ignore", end="")
        return super()._value


class Field(Horizontal):
    def __init__(self, text_input: Input) -> None:
        super().__init__(Static("["), text_input, Static("]"))


class PlainOptionList(OptionList):
    def render_line(self, y: int) -> Strip:
        return flatten_bars(super().render_line(y))
