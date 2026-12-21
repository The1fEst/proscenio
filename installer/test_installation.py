import os
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

DIRECTORY = Path(__file__).resolve().parent
RECOVERY_KEY = "-".join(["cbdefghi", "jklnrtuv"] * 4)
GREETD_PAM = """#%PAM-1.0

auth       required     pam_securetty.so
auth       requisite    pam_nologin.so
auth       include      system-local-login
account    include      system-local-login
session    include      system-local-login
-auth      optional     pam_oo7.so
-session   optional     pam_oo7.so auto_start
"""
LOGIN_PAM = """#%PAM-1.0

auth       requisite    pam_nologin.so
auth       include      system-local-login
account    include      system-local-login
session    include      system-local-login
password   include      system-local-login
"""
PASSWD_PAM = """#%PAM-1.0
auth\t\tinclude\t\tsystem-auth
account\t\tinclude\t\tsystem-auth
password\tinclude\t\tsystem-auth
"""
GPT_TABLE = """label: gpt
label-id: 6A9E3C52-0000-4000-8000-000000000000
device: disk.img
unit: sectors
first-lba: 2048
last-lba: 4194270
sector-size: 512

disk.img1 : start=        2048, size=      409600, type=C12A7328-F81F-11D2-BA4B-00A0C93EC93B, uuid=AAAAAAAA-0000-4000-8000-000000000001
"""


PACMAN_INCLUDES_MIRROR_LIST = (
    Path("/etc/pacman.conf").is_file() and "Include = /etc/pacman.d/mirrorlist" in Path("/etc/pacman.conf").read_text()
)
UNSTUBBED_COMMANDS = ("systemctl", "pacman", "pacman-key", "pacstrap", "mount", "umount", "arch-chroot")


def run_bash(script: str, *arguments: str, **environment: str) -> subprocess.CompletedProcess:
    guards = "".join(
        f'{name}() {{ echo "{name} is not stubbed: $*" >&2; return 1; }}\n' for name in UNSTUBBED_COMMANDS
    )
    with tempfile.TemporaryDirectory() as sandbox:
        return subprocess.run(
            [
                "bash",
                "-c",
                f'source "{DIRECTORY}/installation.sh"\n{guards}'
                f'MIRROR_DIRECTORY="{sandbox}/mirrors" MIRROR_LIST="{sandbox}/mirrorlist"\n{script}',
                "test",
                *arguments,
            ],
            capture_output=True,
            text=True,
            env=os.environ | environment,
            timeout=60,
        )


class AnswersTest(unittest.TestCase):
    ACCEPTED_VALUES = [
        ("is_user_name", "ann"),
        ("is_host_name", "my-pc"),
        ("is_size", "0"),
        ("is_recovery_key", RECOVERY_KEY),
        ("is_keyboard", "us,ru ,phonetic"),
        ("is_keyboard", "us "),
        ("is_password", "top secret ü"),
        ("is_video_driver_list", "amd nvidia"),
        ("is_application_list", "bluetooth print firewall"),
        ("is_application_list", ""),
        ("is_font_list", "ttf-liberation ttf-dejavu"),
        ("is_font_list", ""),
        ("is_encryption", "none"),
        ("is_kernel", "linux-lts"),
        ("is_kernel", "linux-cachyos-lts"),
        ("is_kernel", "linux-cachyos-eac"),
        ("is_kernel", "linux-omarchy-muqss"),
        ("is_dotfiles", "none"),
        ("is_dotfiles", "hypr-dots"),
    ]
    REJECTED_VALUES = [
        ("is_user_name", "greeter"),
        ("is_user_name", "cups"),
        ("is_user_name", "Ann"),
        ("is_host_name", "-pc"),
        ("is_size", "010"),
        ("is_size", "1; true"),
        ("is_recovery_key", RECOVERY_KEY + "-"),
        ("is_keyboard", "us,xx "),
        ("is_keyboard", "us nothing"),
        ("is_keyboard", "us,de,fr,ru,it "),
        ("is_password", ""),
        ("is_password", "a\tb"),
        ("is_video_driver_list", "nvidia nouveau"),
        ("is_application_list", "bluetooth sound"),
        ("is_application_list", "bluetooth,print"),
        ("is_font_list", "ttf-dejavu *"),
        ("is_encryption", ""),
        ("is_encryption", "home tpm"),
        ("is_encryption", "yes"),
        ("is_kernel", ""),
        ("is_kernel", "linux linux-lts"),
        ("is_kernel", "linux-rt"),
        ("is_dotfiles", ""),
        ("is_dotfiles", "none hypr-dots"),
        ("is_dotfiles", "dots"),
    ]

    def test_validators(self) -> None:
        for expected_code, cases in ((0, self.ACCEPTED_VALUES), (1, self.REJECTED_VALUES)):
            for validator, value in cases:
                with self.subTest(validator=validator, value=value):
                    result = run_bash(f'{validator} "$1"', value)
                    self.assertEqual(result.returncode, expected_code, result.stdout + result.stderr)

    def test_values_are_taken_literally(self) -> None:
        with tempfile.NamedTemporaryFile("w") as file:
            file.write("# a comment\n\nUSER_PASSWORD= a=b $(id) \"'\\ \nHOST_NAME=pc")
            file.flush()
            result = run_bash('read_answers "$1"; printf "%s|%s" "$USER_PASSWORD" "$HOST_NAME"', file.name)
        self.assertEqual(result.stdout, " a=b $(id) \"'\\ |pc")

    def test_empty_applications_stay_empty(self) -> None:
        for file_text, expected in (("", "bluetooth print firewall|"), ("APPLICATIONS=\nFONTS=\n", "|")):
            with self.subTest(file_text=file_text), tempfile.NamedTemporaryFile("w") as file:
                file.write(file_text)
                file.flush()
                result = run_bash('read_answers "$1"; printf "%s|%s" "$APPLICATIONS" "$FONTS"', file.name)
            self.assertEqual(result.stdout, expected)

    def test_unknown_name_is_refused(self) -> None:
        with tempfile.NamedTemporaryFile("w") as file:
            file.write("PATH=/tmp\n")
            file.flush()
            result = run_bash('read_answers "$1"', file.name)
        self.assertEqual((result.returncode, result.stderr), (1, "The answers have an unknown name: PATH\n"))


class NetworkTest(unittest.TestCase):
    SCRIPT = """
DOTFILES=$1
curl() {
  case $* in
    *-fsSI*) echo "date: $(date -uR)" ;;
    *proscenio.git/info/refs*) printf '0000refs/heads/main\\0' ;;
    *hypr-dots.git/info/refs*) printf '0000refs/heads/other\\0' ;;
  esac
}
timedatectl() { echo yes; }
check_network
"""

    def test_the_branches_to_install_from_have_to_exist(self) -> None:
        for dotfiles, branch, error in (
            ("none", "main", ""),
            ("none", "test", "No branch test could be read from https://github.com/The1fEst/proscenio.git.\n"),
            ("hypr-dots", "main", "No branch main could be read from https://github.com/The1fEst/hypr-dots.git.\n"),
        ):
            with self.subTest(dotfiles=dotfiles, branch=branch):
                result = run_bash(self.SCRIPT, dotfiles, PROSCENIO_BRANCH=branch)
                self.assertEqual((result.returncode, result.stderr), (1 if error else 0, error))


class PamTest(unittest.TestCase):
    def edit(self, text: str, expected_count: int) -> tuple[int, str]:
        with tempfile.TemporaryDirectory() as directory:
            file = Path(directory) / "service"
            file.write_text(text)
            script = 'add_home_to_pam "$1" "$2"; add_home_to_pam "$1" "$2"'
            result = run_bash(script, str(file), str(expected_count))
            return result.returncode, [" ".join(line.split()) for line in file.read_text().splitlines()]

    def test_greetd(self) -> None:
        code, lines = self.edit(GREETD_PAM, 3)
        self.assertEqual(code, 0)
        self.assertEqual(
            lines[2:],
            [
                "auth required pam_securetty.so",
                "auth requisite pam_nologin.so",
                "auth requisite pam_faillock.so preauth",
                "auth include system-local-login",
                "auth requisite pam_proscenio_home.so",
                "account include system-local-login",
                "session requisite pam_proscenio_home.so",
                "session include system-local-login",
                "session requisite pam_proscenio_home.so",
                "-auth optional pam_oo7.so",
                "-session optional pam_oo7.so auto_start",
            ],
        )

    def test_login_and_passwd(self) -> None:
        self.assertEqual(self.edit(LOGIN_PAM, 4)[0], 0)
        self.assertEqual(self.edit(LOGIN_PAM, 4)[1][-1], "password optional pam_proscenio_home.so")
        code, lines = self.edit(PASSWD_PAM, 1)
        self.assertEqual(code, 0)
        self.assertEqual(
            lines[-2:], ["password include system-auth", "password optional pam_proscenio_home.so"]
        )
        self.assertEqual(lines[1], "auth include system-auth")

    def test_unexpected_file_is_left_alone(self) -> None:
        text = "auth include something-else\n"
        self.assertEqual(self.edit(text, 3), (1, [text.strip()]))


LUKS_TYPE = "CA7D7CCB-63ED-4C53-861C-1742536059CC"
LINUX_TYPE = "0FC63DAF-8483-4772-8E79-3D69D8477DE4"


class PartitionTest(unittest.TestCase):
    SCRIPT = """
read_disk_bytes() { stat -c %s "$1"; }
read_sector_size() { echo 512; }
wait_for_partitions() { :; }
TABLE_BACKUP=$1.dump
DISK=$1
ENCRYPTION=$2
DISK_SPACE=$3
SYSTEM_GIB=1
SECTOR_SIZE=512
SPACE_BYTES=$(stat -c %s "$DISK")
if [[ $DISK_SPACE == free ]]; then
  read -r FREE_START_SECTOR SPACE_BYTES < <(measure_free_space "$DISK")
fi
partition_disk >&2
sfdisk --dump "$DISK"
echo ---
delete_new_partitions >&2
sfdisk --dump "$DISK"
"""

    def partition(self, encryption: str, disk_space: str) -> tuple[list[str], list[str]]:
        with tempfile.TemporaryDirectory() as directory:
            disk = Path(directory) / "disk.img"
            with disk.open("wb") as file:
                file.truncate(4 * 1024**3)
            table = GPT_TABLE.replace("last-lba: 4194270", "last-lba: 8388574")
            subprocess.run(["sfdisk", "--quiet", str(disk)], input=table, text=True, check=True)
            result = run_bash(self.SCRIPT, str(disk), encryption, disk_space)
            self.assertEqual(result.returncode, 0, result.stderr)
            return tuple(
                [line.partition(" : ")[2] for line in part.splitlines() if " : " in line]
                for part in result.stdout.split("---\n")
            )

    def test_free_space_keeps_the_other_partition(self) -> None:
        for encryption, names, system_type in (
            ("home", ["ESP", "System", "Home"], LUKS_TYPE),
            ("tpm", ["ESP", "System"], LUKS_TYPE),
            ("password", ["ESP", "System"], LUKS_TYPE),
            ("none", ["ESP", "System"], LINUX_TYPE),
        ):
            with self.subTest(encryption=encryption):
                new_table, restored_table = self.partition(encryption, "free")
                self.assertEqual([line.rpartition("name=")[2].strip('"') for line in new_table[1:]], names)
                self.assertIn(f"type={system_type}", new_table[2])
                self.assertEqual(restored_table, new_table[:1])

    def test_whole_disk(self) -> None:
        for encryption, partition_count, system_type in (("home", 3, LUKS_TYPE), ("none", 2, LINUX_TYPE)):
            with self.subTest(encryption=encryption):
                new_table, _ = self.partition(encryption, "whole")
                sizes = [int(line.partition("size=")[2].partition(",")[0]) * 512 for line in new_table]
                self.assertEqual(sizes[0], 1024**3)
                self.assertEqual(sizes[1] == 1024**3, encryption == "home")
                self.assertEqual(len(sizes), partition_count)
                self.assertIn(f"type={system_type}", new_table[1])


class KernelTest(unittest.TestCase):
    def test_nvidia_driver_fits_the_kernel(self) -> None:
        script = """
KERNEL=$1 VIDEO_DRIVERS=nvidia
list_wanted_firmware() { :; }
list_packages
"""
        for kernel, driver_packages in (
            ("linux", {"nvidia-open"}),
            ("linux-lts", {"nvidia-open-lts"}),
            ("linux-zen", {"nvidia-open-dkms", "linux-zen-headers"}),
            ("linux-hardened", {"nvidia-open-dkms", "linux-hardened-headers"}),
            ("linux-cachyos", {"linux-cachyos-nvidia-open"}),
            ("linux-cachyos-lts", {"linux-cachyos-lts-nvidia-open"}),
            ("linux-cachyos-eac", {"linux-cachyos-eac-nvidia-open"}),
            ("linux-omarchy", {"linux-omarchy-nvidia-open"}),
            ("linux-omarchy-eevdf", {"linux-omarchy-eevdf-nvidia-open"}),
            ("linux-omarchy-muqss", {"linux-omarchy-muqss-nvidia-open"}),
        ):
            with self.subTest(kernel=kernel):
                packages = run_bash(script, kernel).stdout.split()
                kernel_packages = {name for name in packages if name.startswith(("linux", "nvidia"))}
                self.assertEqual(
                    kernel_packages, {kernel, "linux-firmware", "nvidia-utils"} | driver_packages
                )

    def test_applications_and_fonts_decide_about_packages(self) -> None:
        script = """
KERNEL=linux VIDEO_DRIVERS=virtual APPLICATIONS=$1 FONTS=$2
list_wanted_firmware() { :; }
list_packages
"""
        printer_packages = {"cups", "cups-pk-helper", "nss-mdns", "system-config-printer"}
        for applications, fonts, expected in (
            ("bluetooth print firewall", "", printer_packages),
            ("bluetooth firewall", "", set()),
            ("", "ttf-liberation ttf-dejavu", {"ttf-liberation", "ttf-dejavu"}),
            ("print", "ttf-liberation", printer_packages | {"ttf-liberation"}),
        ):
            with self.subTest(applications=applications, fonts=fonts):
                packages = set(run_bash(script, applications, fonts).stdout.split())
                optional_packages = printer_packages | {"ttf-liberation", "ttf-dejavu"}
                self.assertEqual(packages & optional_packages, expected)
                self.assertIn("ufw", packages)

    def test_boot_image_is_built_from_the_chosen_kernel(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            script = """
TARGET=$1 KERNEL=linux-zen KERNEL_IMAGE=/efi/EFI/Linux/arch-linux-zen.efi
format_root_options() { :; }
configure_boot_image
"""
            result = run_bash(script, directory)
            self.assertEqual(result.returncode, 0, result.stderr)
            presets = list(Path(directory, "etc/mkinitcpio.d").iterdir())
            self.assertEqual([preset.name for preset in presets], ["linux-zen.preset"])
            self.assertEqual(
                presets[0].read_text().splitlines(),
                [
                    'ALL_kver="/boot/vmlinuz-linux-zen"',
                    "PRESETS=('default')",
                    'default_uki="/efi/EFI/Linux/arch-linux-zen.efi"',
                ],
            )


class FirmwareTest(unittest.TestCase):
    MODINFO = """#!/usr/bin/env bash
[[ $1 == -F && $2 == firmware ]] || exit 1
for module in "${@:3}"; do
  case $module in
    liquidio) echo liquidio/lio_210sv_nic.bin ;;
    mlxsw_spectrum) echo mellanox/mlxsw_spectrum-13.2010.1006.mfa2 ;;
    mwifiex_pcie) echo mrvl/pcie8897_uapsta.bin ;;
    nfp) echo netronome/nic_AMDA0081-0001_1x40.nffw ;;
    qed) echo qed/qed_init_values_zipped-8.59.1.0.bin ;;
    qla2xxx) echo ql2300_fw.bin ;;
    r8169) echo rtl_nic/rtl8168d-1.fw ;;
  esac
done
"""

    def test_packages_come_from_the_loaded_modules(self) -> None:
        script = """
KERNEL=linux VIDEO_DRIVERS=virtual PATH=$1:$PATH
lsmod() { echo Module Size Used by; printf '%s 1 0\\n' $MODULES; }
list_packages
"""
        for modules, names in (
            ("r8169", []),
            ("qed qla2xxx r8169", ["qlogic"]),
            ("mwifiex_pcie mlxsw_spectrum nfp liquidio", ["liquidio", "marvell", "mellanox", "nfp"]),
        ):
            with self.subTest(modules=modules), tempfile.TemporaryDirectory() as directory:
                modinfo = Path(directory) / "modinfo"
                modinfo.write_text(self.MODINFO)
                modinfo.chmod(0o755)
                result = run_bash(script, directory, MODULES=modules)
                packages = [name for name in result.stdout.split() if name.startswith("linux-firmware-")]
                self.assertEqual(packages, [f"linux-firmware-{name}" for name in names], result.stderr)


class MirrorsTest(unittest.TestCase):
    OLD_LIST = "Server = https://old.example.org/$repo/os/$arch"
    FAKE_RATE_MIRRORS = """#!/usr/bin/env bash
while (($#)); do
  case $1 in
    --save) file=$2; shift ;;
    arch | cachyos) kind=$1 ;;
  esac
  shift
done
case $FAKE_MODE:$kind in
  fail:* | cachyos-fails:cachyos) exit 1 ;;
  empty:*) : >"$file" ;;
  *:arch) printf 'Server = https://a.example.org/$repo/os/$arch\\nServer = https://b.example.org/$repo/os/$arch\\n' >"$file" ;;
  *:cachyos) printf 'Server = https://c.example.org/repo/$arch/$repo\\nServer = https://d.example.org/cachyos/$arch/$repo\\n' >"$file" ;;
esac
"""
    SCRIPT = """
MIRROR_DIRECTORY=$1/mirrors MIRROR_LIST=$1/mirrorlist MIRROR_TIMEOUT_SECONDS=10 KERNEL=linux-cachyos
fetch_rate_mirrors() { [[ $FAKE_MODE != no-package ]]; }
echo "$OLD_LIST" >"$MIRROR_LIST"
rank_mirrors
cat "$MIRROR_LIST"
printf '%s\\n' "${CACHYOS_SERVERS[@]}"
write_cachyos_mirror_lists "$1"
cat "$1"/cachyos{,-v3,-v4}-mirrorlist
"""
    OLD_SERVERS = ["https://cdn77.cachyos.org/repo", "https://mirror.cachyos.org/repo"]
    NOT_RANKED = "The mirrors could not be ranked, the ones of the ISO stay."

    def rank(self, mode: str) -> list[str]:
        with tempfile.TemporaryDirectory() as directory:
            tool = Path(directory, "mirrors/root/usr/bin/rate-mirrors")
            tool.parent.mkdir(parents=True)
            tool.write_text(self.FAKE_RATE_MIRRORS)
            tool.chmod(0o755)
            result = run_bash(self.SCRIPT, directory, FAKE_MODE=mode, OLD_LIST=self.OLD_LIST)
        self.assertEqual(result.returncode, 0, result.stderr)
        return result.stdout.splitlines()

    @staticmethod
    def build_cachyos_lists(servers: list[str]) -> list[str]:
        return [f"Server = {server}/$arch{suffix}/$repo" for suffix in ("", "_v3", "_v4") for server in servers]

    def test_ranked_mirrors_replace_the_old_ones(self) -> None:
        servers = ["https://c.example.org/repo", "https://d.example.org/cachyos"]
        self.assertEqual(
            self.rank("ok"),
            ["Server = https://a.example.org/$repo/os/$arch", "Server = https://b.example.org/$repo/os/$arch"]
            + servers
            + self.build_cachyos_lists(servers),
        )

    def test_failed_ranking_keeps_the_old_lists(self) -> None:
        for mode in ("fail", "empty", "no-package"):
            with self.subTest(mode=mode):
                self.assertEqual(
                    self.rank(mode),
                    [self.NOT_RANKED, self.OLD_LIST] + self.OLD_SERVERS + self.build_cachyos_lists(self.OLD_SERVERS),
                )

    def test_failed_ranking_of_cachyos_keeps_only_its_servers(self) -> None:
        lines = self.rank("cachyos-fails")
        self.assertEqual(
            lines[:2],
            ["Server = https://a.example.org/$repo/os/$arch", "Server = https://b.example.org/$repo/os/$arch"],
        )
        self.assertEqual(lines[2:], self.OLD_SERVERS + self.build_cachyos_lists(self.OLD_SERVERS))

    def test_kernel_decides_about_ranking_and_checking_packages(self) -> None:
        script = """
KERNEL=$1 ENCRYPTION=password
claim_computer() { :; }
check_network() { :; }
rank_mirrors() { echo ranked; }
check_cachyos_packages() { echo "checked CachyOS"; }
check_omarchy_packages() { echo "checked Omarchy"; }
check_computer
"""
        for kernel, lines in (
            ("linux-cachyos", ["ranked", "checked CachyOS"]),
            ("linux-omarchy", ["checked Omarchy"]),
            ("linux", ["ranked"]),
        ):
            with self.subTest(kernel=kernel):
                self.assertEqual(run_bash(script, kernel).stdout.splitlines(), lines)


class PackageInstallationTest(unittest.TestCase):
    SCRIPT = """
TARGET=/mnt KERNEL=$1 HAS_RANKED_CACHYOS_MIRRORS=$2 PACSTRAP_ATTEMPTS=3 failures=$3 count=0
list_packages() { echo base; }
systemctl() { :; }
pacman() { :; }
pacstrap() { echo pacstrap; ((++count > failures)) || return 1; }
find_cpu_level() { :; }
add_cachyos_repositories() { :; }
run_in_target() { :; }
write_cachyos_mirror_lists() { echo "lists $1"; }
install_base
"""

    def install(self, kernel: str, has_ranked_mirrors: int, failures: int) -> subprocess.CompletedProcess:
        return run_bash(self.SCRIPT, kernel, str(has_ranked_mirrors), str(failures))

    def test_failed_installation_is_repeated(self) -> None:
        for failures, status, count in ((0, 0, 1), (2, 0, 3), (3, 1, 3)):
            with self.subTest(failures=failures):
                result = self.install("linux", 0, failures)
                self.assertEqual(result.returncode, status, result.stderr)
                self.assertEqual(result.stdout.count("pacstrap"), count)
                self.assertEqual("could not be installed in 3 attempts" in result.stderr, status == 1)

    def test_ranked_lists_of_cachyos_go_to_the_new_system(self) -> None:
        for kernel, has_ranked_mirrors, is_written in (
            ("linux-cachyos", 1, True),
            ("linux-cachyos", 0, False),
            ("linux", 1, False),
        ):
            with self.subTest(kernel=kernel, has_ranked_mirrors=has_ranked_mirrors):
                result = self.install(kernel, has_ranked_mirrors, 0)
                self.assertEqual("lists /mnt/etc/pacman.d" in result.stdout, is_written, result.stderr)

    def test_omarchy_repository_goes_to_the_new_system(self) -> None:
        script = """
TARGET=/mnt KERNEL=$1 PACSTRAP_ATTEMPTS=1
list_packages() { echo base; }
systemctl() { :; }
pacman() { :; }
pacstrap() { echo "pacstrap $*"; }
write_omarchy_mirror_list() { echo "mirror list $1"; }
add_omarchy_repository() { echo "repository $1"; }
run_in_target() { echo "$*"; }
install_base
"""
        for kernel, lines in (
            (
                "linux-omarchy",
                [
                    "pacstrap -C /run/install-arch/omarchy/pacman.conf -K /mnt base",
                    "mirror list /mnt/etc/pacman.d/mirrorlist",
                    "repository /mnt/etc/pacman.conf",
                    "pacman-key --populate omarchy",
                ],
            ),
            ("linux", ["pacstrap -C /etc/pacman.conf -K /mnt base"]),
        ):
            with self.subTest(kernel=kernel):
                result = run_bash(script, kernel)
                self.assertEqual(result.stdout.splitlines(), lines, result.stderr)


class CachyosTest(unittest.TestCase):
    PACMAN_CONFIG = """[options]
HoldPkg     = pacman glibc
Architecture = auto
SigLevel    = Never

#[testing]
[core]
Include = {directory}/mirrorlist

[extra]
Include = {directory}/mirrorlist
"""

    def test_cpu_level(self) -> None:
        amd = "vendor_id\t: AuthenticAMD\nflags\t\t: fpu avx512_bf16 gfni"
        levels = "  x86-64-v4 (supported, searched)\n  x86-64-v3 (supported, searched)"
        for text, level in (
            (f"{levels}\n{amd}", "znver4"),
            (f"{levels}\n{amd.replace('avx512_bf16 ', '')}", "v4"),
            (f"{levels}\n{amd.replace('AuthenticAMD', 'GenuineIntel')}", "v4"),
            (f"  x86-64-v4\n  x86-64-v3 (supported, searched)\n{amd}", "v3"),
            (f"  x86-64-v4\n  x86-64-v3\n{amd}", ""),
        ):
            with self.subTest(level=level, text=text):
                result = run_bash('detect_cpu_level <<<"$1"', text)
                self.assertEqual(result.stdout, f"{level}\n", result.stderr)

    @unittest.skipUnless(shutil.which("pacman-conf"), "needs pacman")
    def test_pacman_reads_the_repositories(self) -> None:
        script = """
write_cachyos_mirror_lists "$2"
add_cachyos_repositories "$1" "$3"
sed -i "s|/etc/pacman.d|$2|" "$1"
pacman-conf --config "$1" Architecture | xargs
pacman-conf --config "$1" --repo-list | xargs
for repository in $(pacman-conf --config "$1" --repo-list | grep cachyos); do
  pacman-conf --config "$1" --repo "$repository" Server | head -n 1
  pacman-conf --config "$1" --repo "$repository" SigLevel | xargs
done
"""
        server = "https://cdn77.cachyos.org/repo"
        signatures = "PackageRequired PackageTrustedOnly DatabaseOptional DatabaseTrustedOnly"
        for level, architecture, architectures in (
            ("", "x86_64", "x86_64"),
            ("v3", "x86_64_v3", "x86_64 x86_64_v3"),
            ("v4", "x86_64_v4", "x86_64 x86_64_v3 x86_64_v4"),
            ("znver4", "x86_64_v4", "x86_64 x86_64_v3 x86_64_v4"),
        ):
            with self.subTest(level=level), tempfile.TemporaryDirectory() as directory:
                config = Path(directory) / "pacman.conf"
                config.write_text(self.PACMAN_CONFIG.format(directory=directory))
                Path(directory, "mirrorlist").write_text("Server = https://example.org/$repo\n")
                result = run_bash(script, str(config), directory, level)
                names = [f"cachyos{part}-{level}" for part in ("", "-core", "-extra") if level]
                expected_lines = [architectures, " ".join([*names, "cachyos", "core", "extra"])]
                for name in names:
                    expected_lines += [f"{server}/{architecture}/{name}", signatures]
                expected_lines += [f"{server}/x86_64/cachyos", signatures]
                self.assertEqual(result.stdout.splitlines(), expected_lines, result.stderr)

    def test_unexpected_pacman_config_is_refused(self) -> None:
        with tempfile.NamedTemporaryFile("w+") as file:
            file.write("[options]\nArchitecture = auto\n")
            file.flush()
            result = run_bash('add_cachyos_repositories "$1" v3', file.name)
            self.assertEqual(result.returncode, 1)
            self.assertEqual(Path(file.name).read_text(), "[options]\nArchitecture = auto\n")

    def test_failures_are_found_before_the_disk_is_touched(self) -> None:
        script = """
CACHYOS_DIRECTORY=$1/cachyos CACHYOS_PACMAN_CONFIG=$1/cachyos/pacman.conf KERNEL=linux-cachyos
failing_command=$2
claim_computer() { :; }
check_network() { :; }
has_usable_tpm() { :; }
rank_mirrors() { :; }
systemctl() { :; }
write_cachyos_mirror_lists() { :; }
add_cachyos_repositories() { :; }
timeout() { shift; "$@"; }
pacman-key() { echo "pacman-key $*"; [[ "$*" != *"$failing_command"* ]]; }
pacman() { echo "pacman $*" >&2; [[ "$*" != *"$failing_command"* ]]; }
check_computer
echo checked
"""
        key = "882DCFE48E2051D48E2562ABF3B607488DB35A47"
        for failing_command, message in (
            ("--recv-keys", "The signing key of CachyOS could not be read"),
            (f"--lsign-key {key}", "The signing key of CachyOS could not be trusted"),
            ("-Sy", "The repositories of CachyOS could not be read"),
            ("-S --print", "do not fit together"),
        ):
            with self.subTest(failing_command=failing_command), tempfile.TemporaryDirectory() as directory:
                result = run_bash(script, directory, failing_command)
                self.assertEqual(result.returncode, 1, result.stdout + result.stderr)
                self.assertIn(message, result.stderr)
                self.assertNotIn("checked", result.stdout)
        with tempfile.TemporaryDirectory() as directory:
            result = run_bash(script, directory, "nothing")
            self.assertEqual(result.stdout.splitlines()[-1], "checked", result.stderr)
            self.assertIn(f"--recv-keys {key}\n", result.stdout)


class OmarchyTest(unittest.TestCase):
    @unittest.skipUnless(shutil.which("pacman-conf"), "needs pacman")
    def test_pacman_reads_the_repository(self) -> None:
        script = """
add_omarchy_repository "$1"
pacman-conf --config "$1" --repo-list | xargs
pacman-conf --config "$1" --repo omarchy Server
pacman-conf --config "$1" --repo omarchy SigLevel | xargs
"""
        with tempfile.TemporaryDirectory() as directory:
            config = Path(directory) / "pacman.conf"
            config.write_text(CachyosTest.PACMAN_CONFIG.format(directory=directory))
            Path(directory, "mirrorlist").write_text("Server = https://example.org/$repo\n")
            result = run_bash(script, str(config))
            self.assertEqual(
                result.stdout.splitlines(),
                [
                    "omarchy core extra",
                    "https://pkgs.omarchy.org/stable/x86_64",
                    "PackageRequired PackageTrustedOnly DatabaseOptional DatabaseTrustedOnly",
                ],
                result.stderr,
            )

    def test_unexpected_pacman_config_is_refused(self) -> None:
        with tempfile.NamedTemporaryFile("w+") as file:
            file.write("[options]\nArchitecture = auto\n")
            file.flush()
            result = run_bash('add_omarchy_repository "$1"', file.name)
            self.assertEqual(result.returncode, 1)
            self.assertEqual(Path(file.name).read_text(), "[options]\nArchitecture = auto\n")

    @unittest.skipUnless(PACMAN_INCLUDES_MIRROR_LIST, "needs the mirror list of pacman")
    def test_packages_are_checked_against_the_snapshot(self) -> None:
        script = """
OMARCHY_DIRECTORY=$1/omarchy OMARCHY_PACMAN_CONFIG=$1/omarchy/pacman.conf MIRROR_LIST=/etc/pacman.d/mirrorlist
trust_signing_keys() { :; }
check_repository_packages() { :; }
check_omarchy_packages
cat "$OMARCHY_PACMAN_CONFIG"
"""
        with tempfile.TemporaryDirectory() as directory:
            result = run_bash(script, directory)
            lines = result.stdout.splitlines()
            self.assertIn(f"Include = {directory}/omarchy/mirrorlist", lines, result.stderr)
            self.assertNotIn("Include = /etc/pacman.d/mirrorlist", lines)
            self.assertEqual(
                Path(directory, "omarchy/mirrorlist").read_text(),
                "Server = https://stable-mirror.omarchy.org/$repo/os/$arch\n",
            )

    def test_pacman_config_without_the_mirror_list_is_refused(self) -> None:
        script = """
OMARCHY_DIRECTORY=$1/omarchy OMARCHY_PACMAN_CONFIG=$1/omarchy/pacman.conf MIRROR_LIST=$1/mirrorlist
trust_signing_keys() { :; }
check_repository_packages() { echo checked; }
check_omarchy_packages
"""
        with tempfile.TemporaryDirectory() as directory:
            result = run_bash(script, directory)
            self.assertEqual(result.returncode, 1)
            self.assertIn(f"/etc/pacman.conf does not include {directory}/mirrorlist", result.stderr)
            self.assertNotIn("checked", result.stdout)

    @unittest.skipUnless(PACMAN_INCLUDES_MIRROR_LIST, "needs the mirror list of pacman")
    def test_failures_are_found_before_the_disk_is_touched(self) -> None:
        script = """
OMARCHY_DIRECTORY=$1/omarchy OMARCHY_PACMAN_CONFIG=$1/omarchy/pacman.conf KERNEL=linux-omarchy
MIRROR_LIST=/etc/pacman.d/mirrorlist
failing_command=$2
claim_computer() { :; }
check_network() { :; }
has_usable_tpm() { :; }
rank_mirrors() { :; }
systemctl() { :; }
add_omarchy_repository() { :; }
timeout() { shift; "$@"; }
pacman-key() { echo "pacman-key $*"; [[ "$*" != *"$failing_command"* ]]; }
pacman() { echo "pacman $*" >&2; [[ "$*" != *"$failing_command"* ]]; }
check_computer
echo checked
"""
        ed25519_key = "40DFB630FF42BCFFB047046CF0134EE680CAC571"
        rsa_key = "0C370F6E842C95CE724A651F8421F6BC798B6132"
        for failing_command, message in (
            ("--recv-keys", "The signing key of Omarchy could not be read"),
            (f"--lsign-key {ed25519_key} {rsa_key}", "The signing key of Omarchy could not be trusted"),
            ("-Sy", "The repositories of Omarchy could not be read"),
            ("-S --print", "The packages of Omarchy and Arch Linux do not fit together"),
        ):
            with self.subTest(failing_command=failing_command), tempfile.TemporaryDirectory() as directory:
                result = run_bash(script, directory, failing_command)
                self.assertEqual(result.returncode, 1, result.stdout + result.stderr)
                self.assertIn(message, result.stderr)
                self.assertNotIn("checked", result.stdout)
        with tempfile.TemporaryDirectory() as directory:
            result = run_bash(script, directory, "nothing")
            self.assertEqual(result.stdout.splitlines()[-1], "checked", result.stderr)
            self.assertIn("pacman-key --recv-keys pkgs@omarchy.org\n", result.stdout)
            self.assertIn(f"pacman-key --lsign-key {ed25519_key} {rsa_key}\n", result.stdout)
            self.assertIn(f"--config {directory}/omarchy/pacman.conf", result.stderr)


class BootOptionTest(unittest.TestCase):
    def test_options_open_the_disk(self) -> None:
        script = """
TARGET=$1 ENCRYPTION=$2 SYSTEM_PARTITION=partition SYSTEM_OPTIONS=TPM_OPTIONS
[[ $ENCRYPTION != none ]] || SYSTEM_DEVICE=$SYSTEM_PARTITION
cryptsetup() { echo LUKS; }
blkid() { echo "BTRFS_OF_${*: -1}"; }
configure_boot_image
cat "$TARGET/etc/kernel/cmdline"
grep -c sd-encrypt "$TARGET/etc/mkinitcpio.conf.d/install-arch.conf"
"""
        root = "root=/dev/mapper/cryptroot rootflags=subvol=/@ rw quiet"
        for encryption, options, encryption_hook_count in (
            ("home", f"rd.luks.name=LUKS=cryptroot rd.luks.options=LUKS=TPM_OPTIONS {root}", "1"),
            ("tpm", f"rd.luks.name=LUKS=cryptroot rd.luks.options=LUKS=TPM_OPTIONS {root}", "1"),
            ("password", f"rd.luks.name=LUKS=cryptroot {root}", "1"),
            ("none", "root=UUID=BTRFS_OF_partition rootflags=subvol=/@ rw quiet", "0"),
        ):
            with self.subTest(encryption=encryption), tempfile.TemporaryDirectory() as directory:
                result = run_bash(script, directory, encryption)
                self.assertEqual(result.stdout.splitlines(), [options, encryption_hook_count], result.stderr)


class ServiceTest(unittest.TestCase):
    SCRIPT = """
TARGET=$1 APPLICATIONS=$2
run_in_target() { echo "$*"; }
configure_services
"""

    def configure(
        self, hosts: str, ufw: str, applications: str = "bluetooth print firewall"
    ) -> tuple[subprocess.CompletedProcess, str, str]:
        with tempfile.TemporaryDirectory() as directory:
            nsswitch_config = Path(directory, "etc/nsswitch.conf")
            ufw_config = Path(directory, "etc/ufw/ufw.conf")
            ufw_config.parent.mkdir(parents=True)
            nsswitch_config.write_text(hosts)
            ufw_config.write_text(ufw)
            return run_bash(self.SCRIPT, directory, applications), nsswitch_config.read_text(), ufw_config.read_text()

    def test_printers_are_found_and_the_firewall_is_on(self) -> None:
        hosts = "passwd: files systemd\nhosts: mymachines {}resolve [!UNAVAIL=return] files myhostname dns\n"
        result, nsswitch_config, ufw_config = self.configure(hosts.format(""), "# on\nENABLED=no\nLOGLEVEL=low\n")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(nsswitch_config, hosts.format("mdns_minimal [NOTFOUND=return] "))
        self.assertEqual(ufw_config, "# on\nENABLED=yes\nLOGLEVEL=low\n")
        self.assertRegex(
            result.stdout,
            "^systemctl enable .* bluetooth.service avahi-daemon.service cups.path cups.socket ufw.service\n$",
        )

    def test_unchosen_services_are_left_alone(self) -> None:
        hosts, ufw = "hosts: files dns\n", "ENABLED=no\n"
        printed_hosts = "hosts: mdns_minimal [NOTFOUND=return] files dns\n"
        for applications, expected_hosts, expected_ufw, units in (
            ("print", printed_hosts, ufw, "avahi-daemon.service cups.path cups.socket"),
            ("firewall", hosts, "ENABLED=yes\n", "ufw.service"),
            ("bluetooth", hosts, ufw, "bluetooth.service"),
        ):
            with self.subTest(applications=applications):
                result, nsswitch_config, ufw_config = self.configure(hosts, ufw, applications)
                self.assertEqual((nsswitch_config, ufw_config), (expected_hosts, expected_ufw))
                self.assertRegex(result.stdout, f"^systemctl enable .*{units}\n$")
                for unit in ("bluetooth.service", "avahi-daemon.service", "cups.path", "cups.socket", "ufw.service"):
                    self.assertEqual(unit in result.stdout, unit in units, result.stdout)

    PLUGIN_COMMAND = "ann: bash -s https://github.com/The1fEst/proscenio proscenio_hyprland"

    def test_desktop_comes_from_the_shell_and_the_chosen_dotfiles(self) -> None:
        script = """
TARGET=$1 DOTFILES=$2 APPLICATIONS=$3 USER_NAME=ann KEYBOARD_LAYOUTS=us KEYBOARD_VARIANTS=
mkdir -p "$TARGET/etc/sudoers.d"
run_in_target() { echo "root: $*"; }
run_as_user() {
  echo "ann: $*"
  if [[ $1 == tee ]]; then
    grep '^source=(' >&2 || true
  fi
  [[ $1 != sudo ]]
}
install_desktop
"""
        environment = {"PROSCENIO_URL": "https://example.org/proscenio.git", "PROSCENIO_BRANCH": "test"}
        for dotfiles, applications, is_disabled in (
            ("none", "", False),
            ("hypr-dots", "bluetooth print", False),
            ("hypr-dots", "print firewall", True),
        ):
            with self.subTest(dotfiles=dotfiles, applications=applications), tempfile.TemporaryDirectory() as directory:
                result = run_bash(script, directory, dotfiles, applications, **environment)
                self.assertEqual(result.returncode, 0, result.stderr)
                lines = result.stdout.splitlines()
                self.assertIn("root: /usr/lib/proscenio/proscenio-packages set-up ann ddcutil oo7 greetd", lines)
                self.assertIn("ann: systemctl --user enable oo7-daemon.service", lines)
                self.assertIn("ann: env BUILDDIR=/home/ann/.cache/proscenio/package/build makepkg -D /home/ann/.cache/proscenio/package -Afsi --noconfirm", lines)
                self.assertTrue(
                    result.stderr.startswith('source=("proscenio::git+https://example.org/proscenio.git#branch=test"')
                )
                self.assertEqual(any("hypr-dots/install.sh all" in line for line in lines), dotfiles == "hypr-dots")
                self.assertEqual("ann: mkdir -p .config/hypr" in lines, dotfiles == "none")
                self.assertEqual("root: systemctl disable bluetooth.service" in lines, is_disabled)
                self.assertLess(
                    lines.index("ann: env BUILDDIR=/home/ann/.cache/proscenio/package/build makepkg -D /home/ann/.cache/proscenio/package -Afsi --noconfirm"),
                    lines.index("root: /usr/lib/proscenio/proscenio-packages set-up ann ddcutil oo7 greetd"),
                )
                self.assertLess(
                    lines.index("ann: env BUILDDIR=/home/ann/.cache/proscenio/package/build makepkg -D /home/ann/.cache/proscenio/package -Afsi --noconfirm"),
                    lines.index(self.PLUGIN_COMMAND),
                )

    def test_failed_plugin_leaves_a_note(self) -> None:
        script = """
TARGET=$1 DOTFILES=none APPLICATIONS= USER_NAME=ann KEYBOARD_LAYOUTS=us KEYBOARD_VARIANTS=
exec </dev/null
mkdir -p "$TARGET/etc/sudoers.d"
run_in_target() { :; }
run_as_user() {
  echo "ann: $*"
  cat >/dev/null
  [[ $1 != sudo && $1 != bash ]]
}
install_desktop
ls "$TARGET/etc/sudoers.d"
printf 'note: %s\n' "${NOTES[@]}"
"""
        with tempfile.TemporaryDirectory() as directory:
            result = run_bash(script, directory)
        self.assertEqual(result.returncode, 0, result.stderr)
        lines = result.stdout.splitlines()
        self.assertIn(self.PLUGIN_COMMAND, lines)
        self.assertIn("The Hyprland plugin proscenio_hyprland could not be installed.", lines)
        self.assertIn("note: Title bars come from the Hyprland plugin proscenio_hyprland, which could not be installed, see /var/log/install-arch.log.", lines)
        self.assertNotIn("zz-install-arch", lines)

    def test_unexpected_files_are_refused(self) -> None:
        for hosts, ufw in (("passwd: files\n", "ENABLED=no\n"), ("hosts: files dns\n", "LOGLEVEL=low\n")):
            with self.subTest(hosts=hosts):
                self.assertEqual(self.configure(hosts, ufw)[0].returncode, 1)


class HyprlandPluginTest(unittest.TestCase):
    HYPRLAND = """#!/bin/sh
[ "$FAILING_COMMAND" != Hyprland ] || exit 1
echo '{"abiHash": "abc"}'
"""
    HYPRPM = """#!/usr/bin/env python3
import os
import socket
import sys

replies = []
for request in (b"j/version", b"j/plugins list", b"/plugin load x"):
    client = socket.socket(socket.AF_UNIX)
    client.connect(f"{os.environ['XDG_RUNTIME_DIR']}/hypr/{os.environ['HYPRLAND_INSTANCE_SIGNATURE']}/.socket.sock")
    client.sendall(request)
    replies.append(b"".join(iter(lambda: client.recv(8192), b"")).decode())
    client.close()
print(" ".join(sys.argv[1:]), *replies, repr(sys.stdin.read()), sep="|")
sys.exit(os.environ["FAILING_COMMAND"] == sys.argv[1])
"""
    REPLIES = '{"abiHash": "abc"}|[]||\'\''

    def test_hyprpm_reads_the_installed_version_from_a_stand_in(self) -> None:
        commands = [
            f"update|{self.REPLIES}",
            f"add https://example.org/plugin|{self.REPLIES}",
            f"enable example_plugin|{self.REPLIES}",
        ]
        for failing_command, expected_code, expected_commands in (
            ("", 0, commands),
            ("add", 1, commands[:2]),
            ("Hyprland", 1, []),
        ):
            with self.subTest(failing_command=failing_command), tempfile.TemporaryDirectory() as directory:
                tools = Path(directory, "tools")
                tools.mkdir()
                temporary_directory = Path(directory, "tmp")
                temporary_directory.mkdir()
                (tools / "Hyprland").write_text(self.HYPRLAND)
                (tools / "hyprpm").write_text(self.HYPRPM)
                for tool in tools.iterdir():
                    tool.chmod(0o755)
                with open(DIRECTORY / "hyprland-plugin.sh") as script:
                    result = subprocess.run(
                        ["bash", "-s", "https://example.org/plugin", "example_plugin"],
                        stdin=script,
                        capture_output=True,
                        text=True,
                        env=os.environ
                        | {
                            "PATH": f"{tools}:{os.environ['PATH']}",
                            "TMPDIR": str(temporary_directory),
                            "FAILING_COMMAND": failing_command,
                        },
                        timeout=30,
                    )
                self.assertEqual(result.returncode, expected_code, result.stderr)
                self.assertEqual(result.stdout.splitlines(), expected_commands)
                self.assertEqual(list(temporary_directory.iterdir()), [])


class EasyAntiCheatTest(unittest.TestCase):
    def test_needs_secure_boot(self) -> None:
        for secure_boot, status in (("yes", 0), ("no", 1)):
            with self.subTest(secure_boot=secure_boot):
                result = run_bash("KERNEL=linux-cachyos-eac SECURE_BOOT=$1; choose_eac_boot_files", secure_boot)
                self.assertEqual(result.returncode, status)
                self.assertEqual("needs SECURE_BOOT=yes" in result.stderr, status == 1)

    def test_tpm_is_required_and_iommu_is_not(self) -> None:
        script = """
KERNEL=linux-cachyos-eac ENCRYPTION=password ACPI_TABLES=$1
claim_computer() { :; }
check_network() { :; }
check_cachyos_packages() { echo checked; }
rank_mirrors() { :; }
has_usable_tpm() { [[ $has_tpm == yes ]]; }
has_tpm=$2
check_computer
echo "${#NOTES[@]} notes"
"""
        with tempfile.TemporaryDirectory() as directory:
            result = run_bash(script, directory, "no")
            self.assertEqual(result.returncode, 1)
            self.assertIn("needs a TPM 2", result.stderr)
            self.assertNotIn("checked", result.stdout)
            result = run_bash(script, directory, "yes")
            self.assertEqual(result.stdout.splitlines(), ["checked", "1 notes"], result.stderr)
            for table in ("DMAR", "IVRS"):
                path = Path(directory, table)
                path.touch()
                self.assertIn("0 notes", run_bash(script, directory, "yes").stdout)
                path.unlink()

    def test_kernel_and_initramfs_are_separate_files(self) -> None:
        script = """
TARGET=$1 KERNEL=linux-cachyos-eac SECURE_BOOT=yes
format_root_options() { echo root=ROOT; }
choose_eac_boot_files
configure_boot_image
"""
        with tempfile.TemporaryDirectory() as directory:
            result = run_bash(script, directory)
            self.assertEqual(result.returncode, 0, result.stderr)
            preset = Path(directory, "etc/mkinitcpio.d/linux-cachyos-eac.preset").read_text()
            self.assertIn('ALL_kver="/boot/vmlinuz-linux-cachyos-eac"\n', preset)
            self.assertIn('default_image="/boot/initramfs-linux-cachyos-eac.img"\n', preset)
            self.assertNotIn("uki", preset)
            entry = Path(directory, "boot/loader/entries/linux-cachyos-eac.conf").read_text()
            self.assertEqual(
                entry.splitlines()[1:],
                [
                    "linux /vmlinuz-linux-cachyos-eac",
                    "initrd /initramfs-linux-cachyos-eac.img",
                    "options root=ROOT quiet lockdown=integrity lsm=landlock,lockdown,yama,integrity,bpf "
                    "iommu.passthrough=0 intel_iommu=on module.sig_enforce=1 "
                    "sysctl.kernel.kexec_load_disabled=1",
                ],
            )
            self.assertIn("editor no\n", Path(directory, "boot/loader/loader.conf").read_text())
            self.assertFalse(Path(directory, "efi").exists())

    def test_each_boot_file_has_the_signature_of_cachyos_alone(self) -> None:
        script = """
KERNEL=linux-cachyos-eac SECURE_BOOT=yes unsigned_file=$1 file_with_two_signatures=$2
run_in_target() {
  if [[ $2 == --cert ]]; then
    echo "$*"
    [[ $4 != "$unsigned_file" ]]
    return
  fi
  echo "signature 1"
  if [[ $3 == "$file_with_two_signatures" ]]; then
    echo "signature 2"
  fi
}
choose_eac_boot_files
are_boot_files_signed
"""
        files = [
            "/boot/vmlinuz-linux-cachyos-eac",
            "/boot/EFI/systemd/systemd-bootx64.efi",
            "/boot/EFI/BOOT/BOOTX64.EFI",
        ]
        result = run_bash(script, "", "")
        command = "sbverify --cert /usr/share/cachyos-eac/cachyos-eac-ca.crt"
        self.assertEqual(result.stdout.splitlines(), [f"{command} {file}" for file in files], result.stderr)
        self.assertEqual(result.returncode, 0)
        for arguments in [(file, "") for file in files] + [("", file) for file in files]:
            with self.subTest(arguments=arguments):
                result = run_bash(script, *arguments)
                self.assertEqual(result.returncode, 1)
                self.assertIn("".join(arguments), result.stdout.splitlines()[-1])


class VolumeKeyTest(unittest.TestCase):
    UUID = "92a0a1fe-2b63-487a-80d9-59d8f4410bd5"
    VOLUME_KEY = (
        "4411eca7cd69cc75711146df4441deb0bd1e21a57a4f4352fdf5f04be3de92b1"
        "4408e0cd1b951b631b5784ae12f865aa0a1b020c1c5c523fe91268d6822d6000"
    )
    # systemd-cryptsetup names this ID when fixate-volume-key= does not match it.
    ID = "2f5c6110b7747e845fb8fa9526af64fef205eb22c7e79943dcac9ed679d760ec"

    def test_id_is_the_one_of_systemd(self) -> None:
        script = """
cryptsetup() {
  case $1 in
    luksUUID) echo "$UUID" ;;
    luksDump) python3 -c 'import sys; sys.stdout.buffer.write(bytes.fromhex(sys.argv[1]))' "$VOLUME_KEY" >"$5" ;;
  esac
}
mktemp() { command mktemp -d; }
find_volume_key_id partition cryptroot key
"""
        result = run_bash(script, UUID=self.UUID, VOLUME_KEY=self.VOLUME_KEY)
        self.assertEqual(result.stdout, self.ID + "\n", result.stderr)


@unittest.skipUnless(
    any((path / "device").exists() for path in Path("/sys/block").iterdir()), "needs a disk to name"
)
class DryRunTest(unittest.TestCase):
    PASSWORD = "top-secret-password"
    ROOT_PASSWORD = "other-secret-password"

    def install_in_dry_run(self, **changed_answers: str) -> subprocess.CompletedProcess:
        disk = next(path.name for path in Path("/sys/block").iterdir() if (path / "device").exists())
        overrides = f"""
MIRROR_LIST=/etc/pacman.d/mirrorlist
find_disks() {{ echo {disk}; }}
read_disk_bytes() {{ echo $((200 * GIB)); }}
check_network() {{ :; }}
are_boot_files_signed() {{ echo "signed image: $KERNEL_IMAGE"; }}
has_usable_tpm() {{ :; }}
is_keymap() {{ :; }}
is_time_zone() {{ :; }}
"""
        answers = {
            "DISK": disk,
            "ENCRYPTION": "home",
            "SYSTEM_GIB": "100",
            "USER_NAME": "ann",
            "USER_PASSWORD": self.PASSWORD,
            "RECOVERY_KEY": RECOVERY_KEY,
            "VIDEO_DRIVERS": "virtual",
            "SECURE_BOOT": "yes",
        } | changed_answers
        with tempfile.NamedTemporaryFile("w") as file:
            file.writelines(f"{name}={value}\n" for name, value in answers.items())
            file.flush()
            script = f'source "{DIRECTORY}/dry-run.sh"\n{overrides}\ninstall_system "$1"'
            return run_bash(script, file.name)

    def test_prints_every_step_and_no_secret(self) -> None:
        steps = run_bash('printf "%s\\n" "${STEPS[@]%:*}"').stdout.splitlines()
        for encryption, volume_count in (("home", 2), ("tpm", 1), ("password", 1), ("none", 0)):
            with self.subTest(encryption=encryption):
                result = self.install_in_dry_run(ENCRYPTION=encryption)
                self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
                titles = [line[4:] for line in result.stdout.splitlines() if line.startswith("==> ")]
                self.assertEqual(
                    titles, ["Reading the answers", *steps, "Files the installer writes", "Finished"]
                )
                self.assertEqual(result.stdout.count("cryptsetup luksFormat"), volume_count)
                self.assertNotIn(self.PASSWORD, result.stdout + result.stderr)
                self.assertNotIn(RECOVERY_KEY, result.stdout + result.stderr)
                self.assertNotRegex(result.stdout, "ufw (enable|allow)")
                self.assertNotIn("command not found", result.stdout + result.stderr)
                self.assertIn("  bash -s https://github.com/The1fEst/proscenio proscenio_hyprland\n", result.stdout)

    def test_applications_decide_about_what_is_installed(self) -> None:
        for applications, fonts in (("bluetooth print firewall", ""), ("", "ttf-dejavu"), ("firewall", "")):
            with self.subTest(applications=applications):
                result = self.install_in_dry_run(APPLICATIONS=applications, FONTS=fonts)
                self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
                output = result.stdout + result.stderr
                self.assertEqual(" cups " in output, "print" in applications)
                self.assertEqual("/mnt/etc/nsswitch.conf" in output, "print" in applications)
                self.assertEqual("/mnt/etc/ufw/ufw.conf" in output, "firewall" in applications)
                self.assertEqual(" ttf-dejavu" in output, bool(fonts))
                self.assertEqual("bluetooth.service" in output, "bluetooth" in applications)

    def test_encryption_decides_about_the_volumes(self) -> None:
        for encryption, device, tpm_count, has_home_subvolume, is_bound in (
            ("home", "/dev/mapper/cryptroot", 2, False, True),
            ("tpm", "/dev/mapper/cryptroot", 1, True, True),
            ("password", "/dev/mapper/cryptroot", 0, True, False),
            ("none", "/dev/disk/by-partuuid/", 0, True, False),
        ):
            with self.subTest(encryption=encryption):
                output = self.install_in_dry_run(ENCRYPTION=encryption).stdout
                self.assertIn(f"mkfs.btrfs --force {device}", output)
                self.assertEqual(output.count("systemd-cryptenroll --tpm2-device"), tpm_count)
                self.assertEqual("subvolume create /mnt/@home" in output, has_home_subvolume)
                self.assertEqual("pam_proscenio_home.so" in output, not has_home_subvolume)
                self.assertEqual("secure-boot-binding.service" in output, is_bound)
                self.assertEqual("fixate-volume-key" in output, is_bound)
                self.assertEqual("recovery key" in output, encryption != "none")

    def test_recovery_key_is_needed_for_an_encrypted_disk(self) -> None:
        for encryption, status in (("home", 1), ("none", 0)):
            with self.subTest(encryption=encryption):
                result = self.install_in_dry_run(ENCRYPTION=encryption, RECOVERY_KEY="")
                self.assertEqual(result.returncode, status, result.stdout + result.stderr)

    def test_chosen_kernel_is_installed(self) -> None:
        result = self.install_in_dry_run(KERNEL="linux-lts")
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertIn(" linux-lts ", result.stdout)
        self.assertNotIn(" linux ", result.stdout)
        self.assertIn("signed image: /efi/EFI/Linux/arch-linux-lts.efi", result.stdout)
        self.assertIn("/mnt/etc/mkinitcpio.d/linux-lts.preset", result.stdout)

    def test_cachyos_repositories_are_added(self) -> None:
        result = self.install_in_dry_run(KERNEL="linux-cachyos")
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertIn("pacman-key --lsign-key 882DCFE48E2051D48E2562ABF3B607488DB35A47", result.stdout)
        self.assertIn("pacstrap -C /run/install-arch/cachyos/pacman.conf -K /mnt", result.stdout)
        self.assertIn(" cachyos-keyring ", result.stdout)
        self.assertRegex(result.stdout, "add the CachyOS repositories for .* to /etc/pacman.conf")
        self.assertIn("pacman-key --populate cachyos", result.stdout)
        self.assertNotIn("achy", self.install_in_dry_run().stdout)

    @unittest.skipUnless(PACMAN_INCLUDES_MIRROR_LIST, "needs the mirror list of pacman")
    def test_omarchy_repository_is_added(self) -> None:
        result = self.install_in_dry_run(KERNEL="linux-omarchy", VIDEO_DRIVERS="nvidia")
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertIn("pacman-key --recv-keys pkgs@omarchy.org", result.stdout)
        self.assertIn(
            "pacman-key --lsign-key 40DFB630FF42BCFFB047046CF0134EE680CAC571 0C370F6E842C95CE724A651F8421F6BC798B6132",
            result.stdout,
        )
        self.assertIn("write the mirror of Omarchy to /etc/pacman.d/mirrorlist", result.stdout)
        self.assertNotIn("rank the mirrors", result.stdout)
        self.assertIn("pacstrap -C /run/install-arch/omarchy/pacman.conf -K /mnt", result.stdout)
        self.assertIn(" omarchy-keyring", result.stdout)
        self.assertIn(" linux-omarchy-nvidia-open ", result.stdout)
        self.assertIn("add the Omarchy repository to /etc/pacman.conf", result.stdout)
        self.assertIn("pacman-key --populate omarchy", result.stdout)
        self.assertNotIn("omarchy", self.install_in_dry_run().stdout)

    def test_eac_kernel_keeps_the_signatures_of_cachyos(self) -> None:
        result = self.install_in_dry_run(KERNEL="linux-cachyos-eac")
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertIn(" systemd-boot-cachyos-signed cachyos-eac-signing-key", result.stdout)
        self.assertIn("sbctl create-keys", result.stdout)
        self.assertNotIn("sbctl sign", result.stdout)
        self.assertNotIn("/efi", result.stdout.replace("/boot/efi/", ""))
        self.assertIn("bootctl install --root=/mnt --esp-path=/boot ", result.stdout)
        self.assertIn("sbctl enroll-keys --microsoft --custom", result.stdout)
        result = self.install_in_dry_run(KERNEL="linux-cachyos-eac", SECURE_BOOT="no")
        self.assertEqual(result.returncode, 1)
        self.assertIn("KERNEL: linux-cachyos-eac needs SECURE_BOOT=yes", result.stdout)

    def test_root_is_locked_without_a_password(self) -> None:
        for password, is_locked in (("", True), (self.ROOT_PASSWORD, False)):
            with self.subTest(is_locked=is_locked):
                result = self.install_in_dry_run(ROOT_PASSWORD=password)
                self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
                self.assertEqual("passwd --lock root" in result.stdout, is_locked)
                self.assertEqual(result.stdout.count("chpasswd"), 1 if is_locked else 2)
                self.assertNotIn(self.ROOT_PASSWORD, result.stdout + result.stderr)

    def test_root_password_is_checked(self) -> None:
        result = self.install_in_dry_run(ROOT_PASSWORD="a\tb")
        self.assertEqual(result.returncode, 1)
        self.assertIn("ROOT_PASSWORD: A password has", result.stdout)


if __name__ == "__main__":
    unittest.main()
