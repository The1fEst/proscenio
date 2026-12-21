SUPPORTED_ENCRYPTIONS=(home tpm password none)
SUPPORTED_KERNELS=(
  linux linux-lts linux-zen linux-hardened linux-cachyos linux-cachyos-eac linux-cachyos-lts linux-omarchy
  linux-omarchy-eevdf linux-omarchy-muqss
)
SUPPORTED_VIDEO_DRIVERS=(amd intel nvidia nouveau virtual)
SUPPORTED_APPLICATIONS=(bluetooth print firewall)
SUPPORTED_FONTS=(ttf-liberation ttf-dejavu)
SUPPORTED_DOTFILES=(none hypr-dots)
PACKAGE_ACCOUNTS=(avahi cups geoclue git greeter i2c nvidia-persistenced pcscd seat)
KEYBOARD_LAYOUTS=us
KEYBOARD_VARIANTS=
KEYMAP=us
LOCALE=en_US.UTF-8
TIME_ZONE=UTC
HOST_NAME=arch
USER_NAME=
USER_PASSWORD=
ROOT_PASSWORD=
ENCRYPTION=
DISK_PASSWORD=
DISK=
DISK_SPACE=whole
SYSTEM_GIB=
SWAP_GIB=0
KERNEL=linux
VIDEO_DRIVERS=
APPLICATIONS="${SUPPORTED_APPLICATIONS[*]}"
FONTS=
DOTFILES=none
SECURE_BOOT=no
RECOVERY_KEY=
ANSWER_NAMES=(
  KEYBOARD_LAYOUTS KEYBOARD_VARIANTS KEYMAP LOCALE TIME_ZONE HOST_NAME USER_NAME USER_PASSWORD ROOT_PASSWORD
  ENCRYPTION DISK_PASSWORD DISK DISK_SPACE SYSTEM_GIB SWAP_GIB KERNEL VIDEO_DRIVERS APPLICATIONS FONTS
  DOTFILES SECURE_BOOT RECOVERY_KEY
)

print_help() {
  cat <<'HELP'
usage: bash install-arch.sh [--dry-run] [--ascii]
       bash install-arch.sh --answers FILE [--dry-run]

Installs Arch Linux with the proscenio shell from the Arch Linux ISO, or encrypts an installed one
in place.
Without --answers a menu asks for everything first.

  --dry-run       shows the whole menu on any Arch Linux computer and then the commands that the
                  installation would run, without running them
  --ascii         draws the menu without line and block characters
  --answers FILE  installs without a menu and without any question

The answers file has one NAME=value per line. The value is taken as it is, without quotes:

  DISK                a disk such as vda
  DISK_SPACE          whole, which erases the disk, free for its largest free space, or installed,
                      which encrypts the Arch Linux on it in place and keeps its files [whole]
  ENCRYPTION          home      a system and a home partition: the TPM 2 opens the system, USER_PASSWORD
                                together with the TPM the home
                      tpm       one partition, opened by the TPM 2
                      password  one partition, opened by DISK_PASSWORD at every start
                      none      one partition that is not encrypted
  SYSTEM_GIB          the size of the system partition, with ENCRYPTION=home only
  SWAP_GIB            the size of the swap file on the system partition [0]
  USER_NAME           the user
  USER_PASSWORD       the password of the user
  ROOT_PASSWORD       the password of root, which is locked without one []
  DISK_PASSWORD       with ENCRYPTION=password only [USER_PASSWORD]
  RECOVERY_KEY        eight groups of eight letters out of cbdefghijklnrtuv, joined by hyphens; not
                      with ENCRYPTION=none
  KEYBOARD_LAYOUTS    XKB layouts in their order, such as us,ru; the login screen starts with the
                      first one, so it needs the letters of the password [us]
  KEYBOARD_VARIANTS   their variants, such as ,phonetic []
  KEYMAP              the keymap of the console [us]
  LOCALE              [en_US.UTF-8]
  TIME_ZONE           [UTC]
  HOST_NAME           [arch]
  KERNEL              one of linux linux-lts linux-zen linux-hardened linux-cachyos linux-cachyos-eac
                      linux-cachyos-lts linux-omarchy linux-omarchy-eevdf linux-omarchy-muqss; the
                      linux-cachyos ones also add the repositories of CachyOS, the linux-omarchy ones
                      move the system to Omarchy's repository and its snapshot of Arch Linux, and
                      linux-cachyos-eac needs a TPM 2 and SECURE_BOOT=yes [linux]
  VIDEO_DRIVERS       one or more of amd intel nvidia nouveau virtual [detected]
  APPLICATIONS        none or more of bluetooth print firewall, separated by spaces: Bluetooth on,
                      printing with cups, and the ufw firewall on; empty for none
                      [bluetooth print firewall]
  FONTS               none or more of ttf-liberation ttf-dejavu, separated by spaces:
                      fonts to install besides the ones of the desktop []
  DOTFILES            none, or hypr-dots for its configs and the apps they use [none]
  SECURE_BOOT         yes or no [no]

With DISK_SPACE=installed only DISK, SYSTEM_GIB, SWAP_GIB, USER_PASSWORD, SECURE_BOOT and
RECOVERY_KEY count, and USER_PASSWORD is the present password of the user. The same file goes on with
an interrupted conversion, which needs its RECOVERY_KEY and keeps its first SECURE_BOOT.

PROSCENIO_URL and PROSCENIO_BRANCH in the environment name another source of the installer and the
shell, HYPR_DOTS_URL and HYPR_DOTS_BRANCH another source of hypr-dots.
HELP
}

is_keymap() {
  localectl list-keymaps | grep -xF -- "$1" >/dev/null ||
    reject "There is no such layout, localectl list-keymaps lists them."
}

is_keyboard() {
  [[ $1 =~ ^[a-z]+(,[a-z]+)*\ [A-Za-z0-9_,-]*$ ]] || reject "Use XKB layouts such as us,ru." || return
  awk -F '\t' -v layouts="${1% *}" -v variants="${1#* }" '
    { has_layout[$1 ":" $2] = 1 }
    END {
      count = split(layouts, layout, ",")
      if (count > 4) exit 1
      split(variants, variant, ",")
      for (i = 1; i <= count; i++) if (!(layout[i] ":" variant[i] in has_layout)) exit 1
    }
  ' "$INSTALLER/xkb-layouts.tsv" || reject "Use up to four of the layouts and variants of XKB."
}

is_locale() {
  grep -xF -- "$1 UTF-8" /usr/share/i18n/SUPPORTED >/dev/null ||
    reject "Name a UTF-8 locale from /usr/share/i18n/SUPPORTED, such as de_DE.UTF-8."
}

is_time_zone() {
  timedatectl list-timezones | grep -xF -- "$1" >/dev/null ||
    reject "Name a zone such as Europe/Berlin, timedatectl list-timezones lists them."
}

is_host_name() {
  [[ $1 =~ ^[a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?$ ]] ||
    reject "Use up to 63 lowercase letters, digits and inner hyphens."
}

list_account_names() {
  { getent passwd && getent group; } | cut -d : -f 1
  printf '%s\n' "${PACKAGE_ACCOUNTS[@]}"
}

is_user_name() {
  [[ $1 =~ ^[a-z_][a-z0-9_-]{0,31}$ ]] ||
    reject "Use up to 32 lowercase letters, digits, hyphens and underscores, starting with a letter or underscore." ||
    return
  if list_account_names | grep -xF -- "$1" >/dev/null; then
    reject "The system uses that name itself."
  fi
}

is_password() {
  [[ -n $1 && $1 != *[[:cntrl:]]* ]] || reject "A password has at least one character and no control characters."
}

is_yes_or_no() {
  [[ $1 == yes || $1 == no ]] || reject "Use yes or no."
}

is_disk_space() {
  [[ $1 == whole || $1 == free || $1 == installed ]] || reject "Use whole, free or installed."
}

is_disk_name() {
  [[ -n $1 && " ${DISKS[*]} " == *" $1 "* && $1 != *" "* ]] || reject "Use one of: ${DISKS[*]}"
}

is_size() {
  [[ $1 =~ ^(0|[1-9][0-9]{0,5})$ ]] || reject "Use a whole number of GiB."
}

is_encryption() {
  [[ -n $1 && " ${SUPPORTED_ENCRYPTIONS[*]} " == *" $1 "* && $1 != *" "* ]] ||
    reject "Use one of: ${SUPPORTED_ENCRYPTIONS[*]}"
}

has_home_partition() {
  [[ $ENCRYPTION == home ]]
}

is_opened_by_tpm() {
  [[ $ENCRYPTION == home || $ENCRYPTION == tpm ]]
}

is_kernel() {
  [[ -n $1 && " ${SUPPORTED_KERNELS[*]} " == *" $1 "* && $1 != *" "* ]] ||
    reject "Use one of: ${SUPPORTED_KERNELS[*]}"
}

is_video_driver_list() {
  local driver
  local drivers
  read -ra drivers <<<"$1"
  ((${#drivers[@]})) || reject "Name at least one of: ${SUPPORTED_VIDEO_DRIVERS[*]}" || return
  for driver in "${drivers[@]}"; do
    [[ " ${SUPPORTED_VIDEO_DRIVERS[*]} " == *" $driver "* ]] ||
      reject "Name one or more of these, separated by spaces: ${SUPPORTED_VIDEO_DRIVERS[*]}" || return
  done
  [[ " $1 " != *" nvidia "* || " $1 " != *" nouveau "* ]] ||
    reject "Name nvidia or nouveau, the nvidia driver blocks nouveau."
}

is_list_of() {
  local item items
  read -ra items <<<"$2"
  for item in "${items[@]}"; do
    [[ " $1 " == *" $item "* ]] || return 1
  done
}

is_application_list() {
  is_list_of "${SUPPORTED_APPLICATIONS[*]}" "$1" ||
    reject "Name none or more of these, separated by spaces: ${SUPPORTED_APPLICATIONS[*]}"
}

is_font_list() {
  is_list_of "${SUPPORTED_FONTS[*]}" "$1" ||
    reject "Name none or more of these, separated by spaces: ${SUPPORTED_FONTS[*]}"
}

is_dotfiles() {
  [[ -n $1 && " ${SUPPORTED_DOTFILES[*]} " == *" $1 "* && $1 != *" "* ]] ||
    reject "Use one of: ${SUPPORTED_DOTFILES[*]}"
}

has_application() {
  [[ " $APPLICATIONS " == *" $1 "* ]]
}

is_recovery_key() {
  [[ $1 =~ ^([cbdefghijklnrtuv]{8}-){7}[cbdefghijklnrtuv]{8}$ ]] ||
    reject "Use eight groups of eight letters out of cbdefghijklnrtuv, joined by hyphens."
}

read_answers() {
  local line name
  while IFS= read -r line || [[ -n $line ]]; do
    if [[ -z $line || $line == '#'* ]]; then
      continue
    fi
    name=${line%%=*}
    [[ $line == *=* && " ${ANSWER_NAMES[*]} " == *" $name "* ]] || fail "The answers have an unknown name: $name"
    printf -v "$name" %s "${line#*=}"
  done <"$1"
}

check_answer() {
  local name=$1
  local validator=$2
  local message
  message=$("$validator" "${3-${!name}}") || fail "$name: $message"
}

require_space() {
  local space_gib=$1
  local minimum_gib=$2
  if ((space_gib >= minimum_gib)); then
    return
  fi
  if [[ $DISK_SPACE == free ]]; then
    fail "DISK: $DISK needs $((minimum_gib + ESP_GIB)) GiB of free space in one piece and a GPT partition table."
  fi
  fail "DISK: $DISK needs $((minimum_gib + ESP_GIB)) GiB."
}

check_answers() {
  local space_gib
  if [[ $DISK_SPACE == installed ]]; then
    check_conversion_answers
    return
  fi
  mapfile -t DISKS < <(find_disks)
  ((${#DISKS[@]})) ||
    fail "No unused disk has $((MIN_SYSTEM_GIB + ESP_GIB)) GiB or more. LVM and RAID keep a disk in use until it is" \
      "released with vgchange -an or mdadm --stop --scan."
  DISK=${DISK#/dev/}
  DISK_PASSWORD=${DISK_PASSWORD:-$USER_PASSWORD}
  VIDEO_DRIVERS=$(xargs -n 1 <<<"${VIDEO_DRIVERS:-$(lspci -n | detect_video_drivers)}" | sort -u | xargs)
  check_answer KEYBOARD_LAYOUTS is_keyboard "$KEYBOARD_LAYOUTS $KEYBOARD_VARIANTS"
  check_answer KEYMAP is_keymap
  check_answer LOCALE is_locale
  check_answer TIME_ZONE is_time_zone
  check_answer HOST_NAME is_host_name
  check_answer USER_NAME is_user_name
  check_answer USER_PASSWORD is_password
  if [[ -n $ROOT_PASSWORD ]]; then
    check_answer ROOT_PASSWORD is_password
  fi
  check_answer DISK_PASSWORD is_password
  check_answer ENCRYPTION is_encryption
  check_answer DISK is_disk_name
  check_answer DISK_SPACE is_disk_space
  check_answer SWAP_GIB is_size
  check_answer KERNEL is_kernel
  check_answer VIDEO_DRIVERS is_video_driver_list
  check_answer APPLICATIONS is_application_list
  check_answer FONTS is_font_list
  check_answer DOTFILES is_dotfiles
  check_answer SECURE_BOOT is_yes_or_no
  if [[ $ENCRYPTION != none ]]; then
    check_answer RECOVERY_KEY is_recovery_key
  fi

  DISK=/dev/$DISK
  [[ ! -e /dev/mapper/home-$USER_NAME ]] || fail "/dev/mapper/home-$USER_NAME is in use. Close it, or restart the ISO."
  HOME_MAPPING=home-$USER_NAME
  HOME_DIRECTORY=$TARGET/home/$USER_NAME
  TARGET_MAPPINGS=("$HOME_MAPPING" "$SYSTEM_MAPPING")
  KERNEL_IMAGE=/efi/EFI/Linux/arch-$KERNEL.efi
  if is_eac_kernel; then
    choose_eac_boot_files
  fi
  SECTOR_SIZE=$(read_sector_size "$DISK")
  SPACE_BYTES=$(read_disk_bytes "$DISK")
  if [[ $DISK_SPACE == free ]]; then
    read -r FREE_START_SECTOR SPACE_BYTES < <(measure_free_space "$DISK")
  fi
  space_gib=$((SPACE_BYTES / GIB - ESP_GIB))
  if ! has_home_partition; then
    require_space "$space_gib" $((MIN_SYSTEM_GIB + SWAP_GIB))
    return
  fi
  require_space "$space_gib" $((MIN_SYSTEM_GIB + SWAP_GIB + MIN_HOME_GIB))
  check_answer SYSTEM_GIB is_size
  ((SYSTEM_GIB >= MIN_SYSTEM_GIB + SWAP_GIB && SYSTEM_GIB <= space_gib - MIN_HOME_GIB)) ||
    fail "SYSTEM_GIB: Use $((MIN_SYSTEM_GIB + SWAP_GIB)) to $((space_gib - MIN_HOME_GIB)) with $SWAP_GIB GiB of swap."
}
