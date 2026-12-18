import asyncio
import os
import re
import signal
import subprocess
import tempfile
from dataclasses import dataclass
from pathlib import Path
from typing import BinaryIO

from answers import Computer, parse_computer

ESCAPE_SEQUENCE = re.compile(r"\x1b(\[[0-?]*[ -/]*[@-~]|\][^\x07\x1b]*(\x07|\x1b\\)|[@-Z\\-_])")
KEYMAPS = Path("/usr/share/kbd/keymaps")
CONTROL_CHARACTER = re.compile(r"[\x00-\x08\x0b-\x1f\x7f-\x9f]")


@dataclass(frozen=True)
class Step:
    title: str
    interruption: str = ""


@dataclass(frozen=True)
class StepCatalog:
    installation: list[Step]
    conversion: list[Step]
    stranded_conversion: list[Step]
    resumption: list[Step]


class BackendError(Exception):
    pass


def clean_line(line: str) -> str:
    text = ESCAPE_SEQUENCE.sub("", line).rstrip("\r").rpartition("\r")[2]
    return CONTROL_CHARACTER.sub("", text).expandtabs()


class LogReader:
    def __init__(self, path: Path) -> None:
        self.path = path
        self.lines: list[str] = []
        self.titles: list[str] = []
        self.outcome: list[str] = []
        self._offset = 0
        self._partial_line = b""

    def read(self) -> list[str]:
        if not self.path.exists():
            return []
        with self.path.open("rb") as file:
            file.seek(self._offset)
            data = file.read()
        self._offset += len(data)
        *complete_lines, self._partial_line = (self._partial_line + data).split(b"\n")
        new_lines = [clean_line(line.decode(errors="replace")) for line in complete_lines]
        for line in new_lines:
            if line.startswith("==> "):
                self.titles.append(line.removeprefix("==> "))
            elif self.titles and self.titles[-1] in ("Failed", "Finished"):
                self.outcome.append(line)
        self.lines += new_lines
        return new_lines


class Installation:
    def __init__(self, process: subprocess.Popen, log: LogReader, error_file: BinaryIO) -> None:
        self.process = process
        self.log = log
        self.error_file = error_file

    def read_outcome(self) -> str:
        self.error_file.seek(0)
        error = self.error_file.read().decode(errors="replace")
        return "\n".join(self.log.outcome).strip() or error.strip() or f"See {self.log.path}."

    def poll(self) -> int | None:
        return self.process.poll()

    def interrupt(self) -> None:
        os.killpg(self.process.pid, signal.SIGINT)


class Backend:
    def __init__(self, directory: Path, log_path: Path, is_dry_run: bool) -> None:
        self.command = ["bash", str(directory / "installation.sh")]
        self.log_path = log_path
        self.is_dry_run = is_dry_run
        if is_dry_run:
            self.command.append("--dry-run")

    def _read_output(self, command: list[str]) -> str:
        result = subprocess.run(command, stdin=subprocess.DEVNULL, capture_output=True, text=True, check=False)
        if result.returncode:
            raise BackendError(result.stderr.strip() or f"{command[0]} failed.")
        return result.stdout

    def describe_computer(self) -> Computer:
        return parse_computer(
            self._read_output([*self.command, "--describe"]),
            self._read_output(["lsblk", "--json", "--bytes", "--output", "NAME,MODEL,SIZE,FSTYPE,LABEL,PARTLABEL"]),
            Path("/proc/meminfo").read_text(),
        )

    async def check_network(self) -> None:
        process = await asyncio.create_subprocess_exec(
            *self.command,
            "--check-network",
            stdin=subprocess.DEVNULL,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.PIPE,
        )
        try:
            _, errors = await process.communicate()
        finally:
            if process.returncode is None:
                process.kill()
                await process.wait()
        if process.returncode:
            raise BackendError(errors.decode(errors="replace").strip() or "The network check failed.")

    def _list_steps(self, option: str) -> list[Step]:
        return [Step(*line.split("\t")) for line in self._read_output([*self.command, option]).splitlines()]

    def list_steps(self) -> StepCatalog:
        return StepCatalog(
            self._list_steps("--list-steps"),
            self._list_steps("--list-conversion-steps"),
            self._list_steps("--list-stranded-steps"),
            self._list_steps("--list-resumption-steps"),
        )

    def list_keymaps(self) -> list[str]:
        # localectl also lists the files in include folders, which hold a few keys only.
        partial_keymaps = {path.name.partition(".map")[0] for path in KEYMAPS.glob("**/include/*")}
        keymaps = self._read_output(["localectl", "list-keymaps"]).splitlines()
        return [keymap for keymap in keymaps if keymap not in partial_keymaps]

    def load_keymap(self, keymap: str) -> None:
        self._read_output(["loadkeys", keymap])

    def _start(self, answers: str, **options) -> subprocess.Popen:
        reader, writer = os.pipe()
        with os.fdopen(writer, "w") as file:
            process = subprocess.Popen(
                [*self.command, "--answers", f"/dev/fd/{reader}"],
                stdin=subprocess.DEVNULL,
                pass_fds=[reader],
                **options,
            )
            os.close(reader)
            file.write(answers)
        return process

    def print_commands(self, answers: str) -> int:
        return self._start(answers).wait()

    def install(self, answers: str) -> Installation:
        self.log_path.unlink(missing_ok=True)
        error_file = tempfile.TemporaryFile()
        process = self._start(answers, stdout=subprocess.DEVNULL, stderr=error_file, start_new_session=True)
        return Installation(process, LogReader(self.log_path), error_file)
