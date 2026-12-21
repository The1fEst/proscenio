#!/usr/bin/env bash
set -euo pipefail

PROSCENIO_URL=${PROSCENIO_URL:-https://github.com/The1fEst/proscenio.git}
PROSCENIO_BRANCH=${PROSCENIO_BRANCH:-main}
HYPR_DOTS_URL=${HYPR_DOTS_URL:-https://github.com/The1fEst/hypr-dots.git}
HYPR_DOTS_BRANCH=${HYPR_DOTS_BRANCH:-main}
INSTALLER=$(dirname "$(readlink -f "${BASH_SOURCE[0]}")")
SHELL_PKGBUILD=$(dirname "$INSTALLER")/packaging/PKGBUILD
PARU_URL=https://aur.archlinux.org/paru.git
PACKAGE_HELPER=/usr/lib/proscenio/proscenio-packages
SETUP_PACKAGES=(ddcutil oo7 greetd)
KEYRING_SERVICE=oo7-daemon.service
HYPRLAND_DEFAULTS=/usr/share/proscenio/hyprland/defaults.lua
PLUGIN_REPOSITORY_URL=https://github.com/The1fEst/proscenio
PLUGIN_NAME=proscenio_hyprland
DESKTOP_PACKAGES=(
  bluez bluez-utils cava ddcutil efibootmgr evolution-data-server ffmpeg geoclue grim hypridle hyprlock hyprpicker
  imagemagick kdialog kitty libjpeg-turbo libqalculate noto-fonts oo7 pipewire pipewire-pulse power-profiles-daemon
  qt6-wayland satty slurp upower wf-recorder wireguard-tools wireplumber wl-clipboard xdg-desktop-portal-gtk
  xdg-desktop-portal-hyprland
)
TARGET=/mnt
SYSTEM_MAPPING=cryptroot
SYSTEM_DEVICE=/dev/mapper/$SYSTEM_MAPPING
LOG=/var/log/install-arch.log
PID_FILE=/run/install-arch.pid
TABLE_BACKUP=/run/install-arch-partition-table.dump
PLATFORM_KEY=/var/lib/sbctl/keys/PK/PK.pem
EFI_VARIABLES=/sys/firmware/efi/efivars
NETWORK_CHECK_URL=http://ping.archlinux.org/nm-check.txt
GIB=$((1024 * 1024 * 1024))
MIB=$((1024 * 1024))
ESP_GIB=1
MIN_SYSTEM_GIB=30
MIN_HOME_GIB=10
ESP_TYPE=c12a7328-f81f-11d2-ba4b-00a0c93ec93b
LUKS_TYPE=ca7d7ccb-63ed-4c53-861c-1742536059cc
LINUX_TYPE=0fc63daf-8483-4772-8e79-3d69d8477de4
TEMPORARY_SUDO_RULE=/etc/sudoers.d/zz-install-arch
ESP_DIRECTORY=/efi
KERNEL_IMAGE=/efi/EFI/Linux/arch-linux.efi
BOOT_LOADER=/usr/lib/systemd/boot/efi/systemd-bootx64.efi
BOOT_LOADER_COPIES=(/efi/EFI/systemd/systemd-bootx64.efi /efi/EFI/BOOT/BOOTX64.EFI)
SIGNATURE_CHECK="sudo sbctl verify"
ENROLLMENT_OPTIONS=(--microsoft)
MOUNT_OPTIONS=noatime,compress=zstd
HOME_MOUNT_OPTIONS=$MOUNT_OPTIONS,nodev,nosuid
TPM_OPTIONS=(--tpm2-device=auto --tpm2-public-key= --tpm2-pcrlock=)
MIRROR_LIST=/etc/pacman.d/mirrorlist
MIRROR_DIRECTORY=/run/install-arch/mirrors
MIRROR_COUNT=20
MIRROR_MAX_DELAY_SECONDS=7200
MIRROR_TIMEOUT_SECONDS=90
PACSTRAP_ATTEMPTS=3
STEPS=(
  "Checking the computer:check_computer"
  "Partitioning the disk:partition_disk"
  "Encrypting the disk:encrypt_volumes"
  "Creating the file systems:create_file_systems"
  "Installing the base system:install_base_system"
  "Configuring the system:configure_system"
  "Installing the desktop, which builds packages and takes a while:install_desktop"
  "Setting up the login:configure_login"
  "Installing the boot loader:install_boot_loader"
  "Setting up Secure Boot:configure_secure_boot"
)

source "$INSTALLER/answers.sh"
source "$INSTALLER/computer.sh"
source "$INSTALLER/conversion.sh"
source "$INSTALLER/cachyos.sh"
source "$INSTALLER/omarchy.sh"
source "$INSTALLER/easy-anti-cheat.sh"

STEP=
STEP_INTERRUPTION=
FREE_START_SECTOR=0
HAS_NEW_PARTITIONS=0
HAS_RANKED_CACHYOS_MIRRORS=0
ESP_UUID=
NEW_PARTITION_UUIDS=()
TARGET_MAPPINGS=()
NOTES=()

fail() {
  echo "$*" >&2
  exit 1
}

start_step() {
  STEP=$1
  STEP_INTERRUPTION=${2:-}
  printf '\n==> %s\n' "$STEP"
  if [[ -n $STEP_INTERRUPTION ]]; then
    echo "$STEP_INTERRUPTION"
  fi
}

reject() {
  echo "$*"
  return 1
}

claim_computer() {
  echo $$ >"$PID_FILE"
}

check_computer() {
  claim_computer
  check_network
  if is_eac_kernel; then
    check_eac_requirements
  elif is_opened_by_tpm; then
    has_usable_tpm || fail "The TPM 2 could not open a test volume. Nothing was changed."
  fi
  if is_omarchy_kernel; then
    check_omarchy_packages
    return
  fi
  rank_mirrors
  if is_cachyos_kernel; then
    check_cachyos_packages
  fi
}

trust_signing_keys() {
  local owner=$1
  local source=$2
  local keys=()
  local attempt
  shift 2
  while (($#)) && [[ $1 != -- ]]; do
    keys+=("$1")
    shift
  done
  shift
  systemctl start pacman-init.service || true
  for attempt in {1..3}; do
    if timeout 60 pacman-key "$@"; then
      pacman-key --lsign-key "${keys[@]}" ||
        fail "The signing key of $owner could not be trusted. Nothing was changed. Choose another kernel."
      return
    fi
  done
  fail "The signing key of $owner could not be read from $source in $attempt attempts." \
    "Nothing was changed. Try again or choose another kernel."
}

check_repository_packages() {
  local owner=$1
  local names packages
  local options=(--config "$2" --dbpath "$3")
  pacman "${options[@]}" -Sy ||
    fail "The repositories of $owner could not be read. Nothing was changed. Try again or choose another kernel."
  names=$(list_packages)
  mapfile -t packages <<<"$names"
  pacman "${options[@]}" -S --print --noconfirm "${packages[@]}" >/dev/null ||
    fail "The packages of $owner and Arch Linux do not fit together at the moment. Nothing was changed." \
      "Try again later or choose another kernel."
}

fetch_rate_mirrors() {
  local cache=$MIRROR_DIRECTORY/cache package
  rm -rf "$MIRROR_DIRECTORY"
  mkdir -p "$cache" "$MIRROR_DIRECTORY/root"
  systemctl start pacman-init.service || true
  timeout "$MIRROR_TIMEOUT_SECONDS" pacman -Sy --needed --noconfirm archlinux-keyring &&
    timeout "$MIRROR_TIMEOUT_SECONDS" pacman -Sw --noconfirm --cachedir "$cache" rate-mirrors || return
  for package in "$cache"/*.pkg.tar.zst; do
    bsdtar -xf "$package" -C "$MIRROR_DIRECTORY/root" usr || return
  done
}

rate_mirrors() {
  local file=$1
  shift
  timeout -k 5 "$MIRROR_TIMEOUT_SECONDS" env LD_LIBRARY_PATH="$MIRROR_DIRECTORY/root/usr/lib" \
    "$MIRROR_DIRECTORY/root/usr/bin/rate-mirrors" --allow-root --protocol https \
    --max-mirrors-to-output "$MIRROR_COUNT" --disable-comments-in-file --disable-untested-fallback \
    --save "$file" "$@" >/dev/null 2>&1 &&
    grep -q '^Server = https://' "$file"
}

rank_mirrors() {
  local ranked_list=$MIRROR_DIRECTORY/mirrorlist
  local servers
  if ! fetch_rate_mirrors || ! rate_mirrors "$ranked_list" arch --max-delay "$MIRROR_MAX_DELAY_SECONDS" ||
    ! install -m 644 "$ranked_list" "$MIRROR_LIST.new" || ! mv -f "$MIRROR_LIST.new" "$MIRROR_LIST"; then
    echo "The mirrors could not be ranked, the ones of the ISO stay."
    return
  fi
  is_cachyos_kernel || return 0
  rate_mirrors "$MIRROR_DIRECTORY/cachyos" cachyos || return 0
  servers=$(sed -n 's|^Server = \(https://.*\)/\$arch/\$repo$|\1|p' "$MIRROR_DIRECTORY/cachyos")
  if [[ -n $servers ]]; then
    mapfile -t CACHYOS_SERVERS <<<"$servers"
    HAS_RANKED_CACHYOS_MIRRORS=1
  fi
}

release_target() {
  local attempt mapping directory is_busy
  rm -f "$PID_FILE" "$TARGET$TEMPORARY_SUDO_RULE"
  if [[ -e $TARGET/swap/swapfile ]]; then
    swapoff "$TARGET/swap/swapfile" 2>/dev/null
  fi
  if [[ -d $TARGET/etc/pacman.d/gnupg ]]; then
    gpgconf --homedir "$TARGET/etc/pacman.d/gnupg" --kill all
  fi
  for attempt in {1..10}; do
    is_busy=0
    for directory in "$SOURCE" "$ESP_MOUNT" "$TARGET"; do
      if mountpoint -q "$directory"; then
        umount -R "$directory" || is_busy=1
      fi
    done
    for mapping in "${TARGET_MAPPINGS[@]}"; do
      if ((!is_busy)) && [[ -e /dev/mapper/$mapping ]]; then
        cryptsetup close "$mapping" || is_busy=1
      fi
    done
    if ((!is_busy)); then
      return 0
    fi
    sleep 1
  done
  echo "$TARGET or an encrypted volume is still in use after $attempt attempts. A restart releases it."
  return 1
}

find_boot_entries() {
  efibootmgr --verbose | awk -v uuid="$ESP_UUID" '
    /^Boot[0-9A-F][0-9A-F][0-9A-F][0-9A-F]/ && index(tolower($0), uuid) { print substr($0, 5, 4) }
  '
}

delete_boot_entries() {
  local number
  for number in $(find_boot_entries); do
    efibootmgr --quiet --bootnum "$number" --delete-bootnum
  done
}

delete_new_partitions() {
  local uuid number table
  table=$(sfdisk --dump "$DISK") || return
  for uuid in "${NEW_PARTITION_UUIDS[@]}"; do
    number=$(awk -v uuid="uuid=$uuid," '
      index(tolower($0), uuid) && match($1, /[0-9]+$/) { print substr($1, RSTART) }
    ' <<<"$table")
    if [[ -n $number ]]; then
      sfdisk --delete "$DISK" "$number" || return
    fi
  done
}

finish() {
  local status=$?
  local note is_released
  trap - EXIT
  trap '' INT TERM HUP PIPE
  set +e
  unset USER_PASSWORD ROOT_PASSWORD DISK_PASSWORD RECOVERY_KEY
  rm -f "$KEY_FILE"
  is_released=1
  if ((${#TARGET_MAPPINGS[@]})); then
    release_target
    is_released=$((!$?))
  fi
  if [[ -n $STEP && -n $ESP_UUID && $DISK_SPACE != installed ]]; then
    delete_boot_entries
  fi
  if [[ -n $STEP ]] && ((HAS_NEW_PARTITIONS)) && { ((!is_released)) || ! delete_new_partitions; }; then
    echo "The ${#NEW_PARTITION_UUIDS[@]} new partitions on $DISK could not be deleted. Delete them after a restart:"
    printf '  PARTUUID %s\n' "${NEW_PARTITION_UUIDS[@]}"
  fi
  if [[ -n $STEP ]]; then
    printf '\n==> Failed\nThe installation failed at this step: %s\nThe log is %s.\n' "$STEP" "$LOG"
    if [[ -n $STEP_INTERRUPTION ]]; then
      echo "$STEP_INTERRUPTION"
    fi
    status=$((status ? status : 1))
  else
    status=0
    printf '\n==> Finished\n'
    print_outcome
    for note in "${NOTES[@]}"; do
      printf '\n%s\n' "$note"
    done
  fi
  exec >&"$ORIGINAL_STDOUT" 2>&"$ORIGINAL_STDERR"
  timeout 5 tail --pid="$LOG_WRITER_PID" -f /dev/null
  exit "$status"
}

print_outcome() {
  if [[ $DISK_SPACE == installed ]]; then
    print_conversion_outcome
    return
  fi
  echo "Arch Linux with proscenio is installed. Remove the installation medium and restart."
  echo
  case $ENCRYPTION in
    home)
      echo "The computer starts as far as the login screen without a question. The password of $USER_NAME logs in"
      echo "and opens the encrypted home."
      echo "The recovery key opens the home at the login screen when the TPM cannot, and the system at its start."
      ;;
    tpm)
      echo "The computer starts as far as the login screen without a question. The recovery key opens the disk at"
      echo "the start when the TPM cannot."
      ;;
    password)
      echo "Every start asks for the disk password, then the login screen asks for the password of $USER_NAME."
      echo "The recovery key works in place of the disk password."
      ;;
    none) echo "The disk is not encrypted, whoever has it can read it." ;;
  esac
  if [[ $ENCRYPTION != none ]]; then
    echo "Keep the recovery key somewhere other than this machine."
  fi
  if [[ $DISK_SPACE == free ]]; then
    echo "The other system is not in the boot menu of this one, start it from the boot menu of the firmware."
  fi
}

wait_for_partitions() {
  local uuid
  udevadm settle
  for uuid in "${NEW_PARTITION_UUIDS[@]}"; do
    [[ -b /dev/disk/by-partuuid/$uuid ]] || fail "The new partitions did not appear."
  done
}

partition_disk() {
  local original_table new_table system_size
  local start_sector=$FREE_START_SECTOR
  local esp_sector_count=$((ESP_GIB * GIB / SECTOR_SIZE))
  local system_sector_count=$((SPACE_BYTES / SECTOR_SIZE - esp_sector_count))
  local home_sector_count
  local system_type=$LUKS_TYPE
  ESP_UUID=$(uuidgen)
  SYSTEM_UUID=$(uuidgen)
  HOME_UUID=$(uuidgen)
  ESP_PARTITION=/dev/disk/by-partuuid/$ESP_UUID
  SYSTEM_PARTITION=/dev/disk/by-partuuid/$SYSTEM_UUID
  HOME_PARTITION=/dev/disk/by-partuuid/$HOME_UUID
  NEW_PARTITION_UUIDS=("$ESP_UUID" "$SYSTEM_UUID")
  if [[ $ENCRYPTION == none ]]; then
    system_type=$LINUX_TYPE
    SYSTEM_DEVICE=$SYSTEM_PARTITION
  fi
  if has_home_partition; then
    NEW_PARTITION_UUIDS+=("$HOME_UUID")
    system_size=", size=${SYSTEM_GIB}GiB"
    home_sector_count=$((system_sector_count - SYSTEM_GIB * GIB / SECTOR_SIZE))
    system_sector_count=$((SYSTEM_GIB * GIB / SECTOR_SIZE))
  fi
  if [[ $DISK_SPACE == whole ]]; then
    {
      echo "label: gpt"
      echo "size=${ESP_GIB}GiB, type=$ESP_TYPE, uuid=$ESP_UUID, name=\"ESP\""
      echo "type=$system_type, uuid=$SYSTEM_UUID, name=\"System\"${system_size:-}"
      if has_home_partition; then
        echo "type=$LUKS_TYPE, uuid=$HOME_UUID, name=\"Home\""
      fi
    } | sfdisk --wipe always --wipe-partitions always "$DISK"
    wait_for_partitions
    return
  fi

  original_table=$(read_partition_table "$DISK")
  echo "$original_table" >"$TABLE_BACKUP"
  [[ $(measure_free_space "$DISK") == "$FREE_START_SECTOR $SPACE_BYTES" ]] ||
    fail "The partition table changed since the check, nothing was written."
  HAS_NEW_PARTITIONS=1
  {
    echo "start=$start_sector, size=$esp_sector_count, type=$ESP_TYPE, uuid=$ESP_UUID, name=\"ESP\""
    start_sector=$((start_sector + esp_sector_count))
    echo "start=$start_sector, size=$system_sector_count, type=$system_type, uuid=$SYSTEM_UUID, name=\"System\""
    start_sector=$((start_sector + system_sector_count))
    if has_home_partition; then
      echo "start=$start_sector, size=$home_sector_count, type=$LUKS_TYPE, uuid=$HOME_UUID, name=\"Home\""
    fi
  } | sfdisk --append --wipe never --wipe-partitions always "$DISK"
  new_table=$(read_partition_table "$DISK")
  if ! has_only_new_partitions "$original_table" "$new_table"; then
    HAS_NEW_PARTITIONS=0
    fail "The partition table does not match what was expected. Nothing was formatted." \
      "To restore it: sfdisk $DISK < $TABLE_BACKUP"
  fi
  wait_for_partitions
}

can_open_volume() {
  # cryptsetup otherwise lets the TPM open the volume, whatever the key is.
  printf '%s' "$2" | cryptsetup open --test-passphrase --disable-external-tokens --key-file=- "$1"
}

require_key() {
  can_open_volume "$1" "$2" || fail "$3 does not open $1."
}

reject_key() {
  if can_open_volume "$1" "$2"; then
    fail "$3 opens $1."
  fi
}

add_key() {
  local partition=$1
  local existing_key=$2
  local new_key=$3
  local slot=$4
  printf '%s' "$existing_key" |
    cryptsetup luksAddKey --batch-mode --pbkdf argon2id --key-file=- --new-key-slot "$slot" \
      "$partition" <(printf '%s' "$new_key")
}

find_volume_key_id() {
  local partition=$1
  local mapping=$2
  local key=$3
  local directory id
  directory=$(mktemp -d /run/install-arch.XXXXXX) || return
  if printf '%s' "$key" | cryptsetup luksDump --batch-mode --dump-volume-key \
    --volume-key-file "$directory/key" --key-file=- "$partition" >/dev/null; then
    id=$(python3 -c '
import hmac, sys
print(hmac.new(sys.stdin.buffer.read(), sys.argv[1].encode(), "sha256").hexdigest())
' "cryptsetup:$mapping:$(cryptsetup luksUUID "$partition")" <"$directory/key") || true
  fi
  rm -r "$directory"
  [[ -n ${id:-} ]] && echo "$id"
}

open_with_tpm() {
  systemd-cryptsetup attach "$1" "$2" - "luks,headless=true,$3"
}

open_with_password() {
  PIN=$USER_PASSWORD open_with_tpm "$1" "$2" tpm2-device=auto
}

enroll_tpm_with_password() {
  PASSWORD=$2 NEWPIN=$USER_PASSWORD systemd-cryptenroll "${TPM_OPTIONS[@]}" --tpm2-with-pin=yes "$1"
}

import_recovery_token() {
  # systemd asks for a recovery key only when a token of this type names its slot.
  echo "{\"type\":\"systemd-recovery\",\"keyslots\":[\"$2\"]}" | cryptsetup token import --json-file=- "$1"
}

encrypt_volume() {
  local partition=$1
  local mapping=$2
  local opener=$3
  local temporary_key volume_key_id
  temporary_key=$(od -An -N32 -vtx1 /dev/urandom | tr -d ' \n')
  printf '%s' "$temporary_key" |
    cryptsetup luksFormat --batch-mode --type luks2 --pbkdf argon2id --key-slot 0 --key-file=- "$partition"

  add_key "$partition" "$temporary_key" "$RECOVERY_KEY" 1
  import_recovery_token "$partition" 1
  require_key "$partition" "$RECOVERY_KEY" "The recovery key"

  case $opener in
    tpm)
      PASSWORD=$temporary_key systemd-cryptenroll "${TPM_OPTIONS[@]}" "$partition"
      volume_key_id=$(find_volume_key_id "$partition" "$mapping" "$temporary_key") ||
        fail "The volume key of $partition could not be read."
      # Without the pinned key, a volume of a thief in place of this one would start with Secure Boot
      # intact, and the TPM would then hand the key of this volume to the system on it.
      SYSTEM_OPTIONS=tpm2-device=auto,fixate-volume-key=$volume_key_id
      open_with_tpm "$mapping" "$partition" "$SYSTEM_OPTIONS"
      ;;
    tpm-and-password)
      enroll_tpm_with_password "$partition" "$temporary_key"
      open_with_password "$mapping" "$partition"
      ;;
    password)
      add_key "$partition" "$temporary_key" "$DISK_PASSWORD" 2
      printf '%s' "$DISK_PASSWORD" | cryptsetup open --key-file=- "$partition" "$mapping"
      ;;
  esac

  systemd-cryptenroll --wipe-slot=0 "$partition"
  reject_key "$partition" "$temporary_key" "The temporary key"
  if [[ $opener != password ]]; then
    reject_key "$partition" "$USER_PASSWORD" "The password, without the TPM,"
  fi
}

encrypt_volumes() {
  if [[ $ENCRYPTION == none ]]; then
    echo "The disk is not encrypted."
    return
  fi
  if is_opened_by_tpm; then
    encrypt_volume "$SYSTEM_PARTITION" "$SYSTEM_MAPPING" tpm
  else
    encrypt_volume "$SYSTEM_PARTITION" "$SYSTEM_MAPPING" password
  fi
  if has_home_partition; then
    encrypt_volume "$HOME_PARTITION" "$HOME_MAPPING" tpm-and-password
  fi
}

mount_subvolumes() {
  local entry
  for entry in "$@"; do
    mount --mkdir -o "$MOUNT_OPTIONS,subvol=/${entry%%:*}" "$SYSTEM_DEVICE" "$TARGET${entry#*:}"
  done
}

create_system_volume() {
  local entry
  SUBVOLUMES=(@:/ @log:/var/log @pkg:/var/cache/pacman/pkg)
  if ((SWAP_GIB)); then
    SUBVOLUMES+=(@swap:/swap)
  fi
  if ! has_home_partition; then
    SUBVOLUMES+=(@home:/home)
  fi
  mkfs.btrfs --force "$SYSTEM_DEVICE"
  mount "$SYSTEM_DEVICE" "$TARGET"
  for entry in "${SUBVOLUMES[@]}"; do
    btrfs subvolume create "$TARGET/${entry%%:*}"
  done
  umount "$TARGET"
  mount_subvolumes "${SUBVOLUMES[@]}"
  if ((SWAP_GIB)); then
    btrfs filesystem mkswapfile --size "${SWAP_GIB}g" "$TARGET/swap/swapfile"
  fi
}

create_file_systems() {
  mkfs.fat -F 32 -n ESP "$ESP_PARTITION"
  create_system_volume
  mount --mkdir -o umask=0077 "$ESP_PARTITION" "$TARGET$ESP_DIRECTORY"
  if has_home_partition; then
    mkfs.btrfs --force "/dev/mapper/$HOME_MAPPING"
    mount --mkdir -o "$HOME_MOUNT_OPTIONS" "/dev/mapper/$HOME_MAPPING" "$HOME_DIRECTORY"
  fi
  if ((SWAP_GIB)); then
    swapon "$TARGET/swap/swapfile"
  fi
}

format_root_options() {
  local volume_uuid options
  if [[ $ENCRYPTION == none ]]; then
    volume_uuid=$(blkid -s UUID -o value "$SYSTEM_DEVICE") || return
    echo "root=UUID=$volume_uuid rootflags=subvol=/@ rw"
    return
  fi
  volume_uuid=$(cryptsetup luksUUID "$SYSTEM_PARTITION") || return
  options="rd.luks.name=$volume_uuid=$SYSTEM_MAPPING"
  if is_opened_by_tpm; then
    options+=" rd.luks.options=$volume_uuid=$SYSTEM_OPTIONS"
  fi
  echo "$options root=$SYSTEM_DEVICE rootflags=subvol=/@ rw"
}

configure_boot_image() {
  local hooks="base systemd keyboard autodetect microcode modconf kms sd-vconsole block sd-encrypt filesystems"
  local modules=
  local root_options
  if [[ " $VIDEO_DRIVERS " == *" nvidia "* ]]; then
    modules="nvidia nvidia_modeset nvidia_uvm nvidia_drm"
  fi
  if [[ $VIDEO_DRIVERS == nvidia ]]; then
    hooks=${hooks/ kms/}
  fi
  if [[ $ENCRYPTION == none ]]; then
    hooks=${hooks/ sd-encrypt/}
  fi
  mkdir -p "$TARGET"/etc/{kernel,mkinitcpio.conf.d,mkinitcpio.d} "$(dirname "$TARGET$KERNEL_IMAGE")"
  printf 'MODULES=(%s)\nHOOKS=(%s)\n' "$modules" "$hooks" >"$TARGET/etc/mkinitcpio.conf.d/install-arch.conf"
  cat >"$TARGET/etc/vconsole.conf" <<CONSOLE
KEYMAP=$KEYMAP
XKBLAYOUT=$KEYBOARD_LAYOUTS
XKBVARIANT=$KEYBOARD_VARIANTS
CONSOLE
  root_options=$(format_root_options)
  if is_eac_kernel; then
    write_eac_boot_files "$root_options"
    return
  fi
  cat >"$TARGET/etc/mkinitcpio.d/$KERNEL.preset" <<PRESET
ALL_kver="/boot/vmlinuz-$KERNEL"
PRESETS=('default')
default_uki="$KERNEL_IMAGE"
PRESET
  echo "$root_options quiet" >"$TARGET/etc/kernel/cmdline"
}

list_nvidia_packages() {
  case $KERNEL in
    linux) echo nvidia-open ;;
    linux-lts) echo nvidia-open-lts ;;
    linux-cachyos* | linux-omarchy*) echo "$KERNEL-nvidia-open" ;;
    *) echo "nvidia-open-dkms $KERNEL-headers" ;;
  esac
  echo nvidia-utils libva-nvidia-driver
}

list_packages() {
  local driver
  local packages=(
    base base-devel btrfs-progs dosfstools git greetd "$KERNEL" linux-firmware mkinitcpio
    networkmanager sof-firmware sudo tpm2-tss ufw "${DESKTOP_PACKAGES[@]}" $FONTS
  )
  if has_application print; then
    packages+=(cups cups-pk-helper nss-mdns system-config-printer)
  fi
  case $(awk '/^vendor_id/ { print $3; exit }' /proc/cpuinfo) in
    GenuineIntel) packages+=(intel-ucode) ;;
    AuthenticAMD) packages+=(amd-ucode) ;;
  esac
  packages+=($(list_wanted_firmware | find_firmware_packages))
  for driver in $VIDEO_DRIVERS; do
    case $driver in
      amd) packages+=(mesa vulkan-radeon) ;;
      intel) packages+=(mesa vulkan-intel intel-media-driver) ;;
      nvidia) packages+=($(list_nvidia_packages)) ;;
      nouveau) packages+=(mesa vulkan-nouveau) ;;
      virtual) packages+=(mesa vulkan-virtio) ;;
    esac
  done
  if [[ $SECURE_BOOT == yes ]]; then
    packages+=(sbctl)
  fi
  if is_cachyos_kernel; then
    packages+=("${CACHYOS_PACKAGES[@]}")
  elif is_omarchy_kernel; then
    packages+=("${OMARCHY_PACKAGES[@]}")
  fi
  if is_eac_kernel; then
    packages+=("${EAC_PACKAGES[@]}")
  fi
  printf '%s\n' "${packages[@]}"
}

install_base() {
  local names packages attempt
  local pacman_config=/etc/pacman.conf
  if is_cachyos_kernel; then
    pacman_config=$CACHYOS_PACMAN_CONFIG
  elif is_omarchy_kernel; then
    pacman_config=$OMARCHY_PACMAN_CONFIG
  fi
  names=$(list_packages)
  mapfile -t packages <<<"$names"
  systemctl start pacman-init.service || true
  pacman -Sy --needed --noconfirm archlinux-keyring
  for ((attempt = 1; ; attempt++)); do
    pacstrap -C "$pacman_config" -K "$TARGET" "${packages[@]}" && break
    ((attempt < PACSTRAP_ATTEMPTS)) || fail "The packages could not be installed in $attempt attempts."
    echo "Installing the packages failed, trying again."
  done
  if is_cachyos_kernel; then
    if ((HAS_RANKED_CACHYOS_MIRRORS)); then
      write_cachyos_mirror_lists "$TARGET/etc/pacman.d"
    fi
    add_cachyos_repositories "$TARGET/etc/pacman.conf" "$(find_cpu_level)"
    run_in_target pacman-key --populate cachyos
  elif is_omarchy_kernel; then
    write_omarchy_mirror_list "$TARGET/etc/pacman.d/mirrorlist"
    add_omarchy_repository "$TARGET/etc/pacman.conf"
    run_in_target pacman-key --populate omarchy
  fi
}

install_base_system() {
  configure_boot_image
  install_base
}

run_in_target() {
  SYSTEMD_IN_CHROOT=1 arch-chroot "$TARGET" "$@"
}

run_as_user() {
  # arch-chroot starts a PID namespace but mounts the /proc of the ISO, where no process finds itself.
  arch-chroot "$TARGET" unshare --mount bash -c 'mount -t proc -o nosuid,nodev,noexec proc /proc && exec "$@"' bash \
    setpriv --reuid "$USER_NAME" --regid "$USER_NAME" --init-groups \
    env -i HOME="/home/$USER_NAME" USER="$USER_NAME" LOGNAME="$USER_NAME" SHELL=/bin/bash \
    TERM="${TERM:-linux}" LANG=C.UTF-8 TMPDIR=/var/tmp SYSTEMD_IN_CHROOT=1 \
    /bin/bash -lc 'cd && "$@"' bash "$@"
}

write_fstab() {
  local entry file_system_uuid esp_file_system_uuid
  file_system_uuid=$(blkid -s UUID -o value "$SYSTEM_DEVICE") || return
  esp_file_system_uuid=$(blkid -s UUID -o value "$ESP_PARTITION") || return
  for entry in "${SUBVOLUMES[@]}"; do
    echo "UUID=$file_system_uuid ${entry#*:} btrfs $MOUNT_OPTIONS,subvol=/${entry%%:*} 0 0"
  done
  echo "UUID=$esp_file_system_uuid $ESP_DIRECTORY vfat umask=0077 0 2"
  if has_home_partition; then
    echo "/dev/mapper/$HOME_MAPPING /home/$USER_NAME btrfs noauto,$HOME_MOUNT_OPTIONS 0 0"
  fi
  if ((SWAP_GIB)); then
    echo "/swap/swapfile none swap defaults 0 0"
  fi
}

configure_services() {
  local units=(NetworkManager.service systemd-timesyncd.service systemd-boot-update.service)
  if has_application bluetooth; then
    units+=(bluetooth.service)
  fi
  if has_application print; then
    sed -i -E '/^hosts:/ s/ (resolve|files|dns)/ mdns_minimal [NOTFOUND=return] \1/' "$TARGET/etc/nsswitch.conf"
    grep '^hosts:.* mdns_minimal ' "$TARGET/etc/nsswitch.conf" >/dev/null ||
      fail "/etc/nsswitch.conf does not have the line to add mdns_minimal to."
    units+=(avahi-daemon.service cups.path cups.socket)
  fi
  if has_application firewall; then
    # ufw enable would load the rules into the kernel of the ISO, whose network arch-chroot shares.
    sed -i 's/^ENABLED=.*/ENABLED=yes/' "$TARGET/etc/ufw/ufw.conf"
    grep -x 'ENABLED=yes' "$TARGET/etc/ufw/ufw.conf" >/dev/null ||
      fail "/etc/ufw/ufw.conf does not have the line that turns ufw on."
    units+=(ufw.service)
  fi
  run_in_target systemctl enable "${units[@]}"
}

configure_system() {
  write_fstab >"$TARGET/etc/fstab"
  echo "$HOST_NAME" >"$TARGET/etc/hostname"
  printf '%s UTF-8\n' en_US.UTF-8 "$LOCALE" | sort -u >>"$TARGET/etc/locale.gen"
  echo "LANG=$LOCALE" >"$TARGET/etc/locale.conf"
  run_in_target locale-gen
  ln -sf "/usr/share/zoneinfo/$TIME_ZONE" "$TARGET/etc/localtime"

  run_in_target useradd --no-create-home --groups wheel --shell /bin/bash "$USER_NAME"
  mkdir -p "$HOME_DIRECTORY"
  cp -rT "$TARGET/etc/skel" "$HOME_DIRECTORY"
  run_in_target chown -R "$USER_NAME:$USER_NAME" "/home/$USER_NAME"
  chmod 700 "$HOME_DIRECTORY"
  printf '%s:%s\n' "$USER_NAME" "$USER_PASSWORD" | run_in_target chpasswd
  if [[ -n $ROOT_PASSWORD ]]; then
    printf 'root:%s\n' "$ROOT_PASSWORD" | run_in_target chpasswd
  else
    run_in_target passwd --lock root
  fi
  unset USER_PASSWORD ROOT_PASSWORD DISK_PASSWORD RECOVERY_KEY
  (umask 0337 && echo '%wheel ALL=(ALL:ALL) ALL' >"$TARGET/etc/sudoers.d/wheel")
  configure_services
}

install_paru() {
  local clone=/home/$USER_NAME/.cache/paru/clone/paru
  run_as_user git clone --depth 1 "$PARU_URL" "$clone"
  run_as_user makepkg -D "$clone" -si --noconfirm
}

install_shell() {
  local package=/home/$USER_NAME/.cache/proscenio/package
  local pkgbuild depends
  pkgbuild=$(<"$SHELL_PKGBUILD")
  [[ $pkgbuild =~ \"proscenio::git\+[^\"]*\" ]] || fail "$SHELL_PKGBUILD has no git source of proscenio."
  pkgbuild=${pkgbuild/"${BASH_REMATCH[0]}"/"\"proscenio::git+$PROSCENIO_URL#branch=$PROSCENIO_BRANCH\""}
  mapfile -t depends < <(source "$SHELL_PKGBUILD" && printf '%s\n' "${depends[@]}")
  run_as_user mkdir -p "$package"
  printf '%s\n' "$pkgbuild" | run_as_user tee "$package/PKGBUILD" >/dev/null
  run_as_user paru -S --needed --noconfirm --skipreview --asdeps "${depends[@]}"
  run_as_user env BUILDDIR="$package/build" makepkg -D "$package" -Afsi --noconfirm
}

install_hyprland_plugin() {
  if run_as_user bash -s "$PLUGIN_REPOSITORY_URL" "$PLUGIN_NAME" <"$INSTALLER/hyprland-plugin.sh"; then
    return
  fi
  echo "The Hyprland plugin $PLUGIN_NAME could not be installed."
  NOTES+=("Title bars come from the Hyprland plugin $PLUGIN_NAME, which could not be installed, see $LOG.
Settings › Appearance › Windows › Title bars installs it.")
}

install_hypr_dots() {
  local clone=/home/$USER_NAME/.local/share/hypr-dots
  run_as_user git clone --branch "$HYPR_DOTS_BRANCH" "$HYPR_DOTS_URL" "$clone"
  # gsettings saves nothing without a session bus and still reports success.
  run_as_user dbus-run-session -- "$clone/install.sh" all
  if ! has_application bluetooth; then
    run_in_target systemctl disable bluetooth.service
  fi
}

install_desktop() {
  local rule=$TARGET$TEMPORARY_SUDO_RULE
  # sudo drops the variable otherwise, and systemctl would then talk to the systemd of the ISO, whose
  # /run arch-chroot shares with the new system.
  (umask 0337 && cat >"$rule") <<RULE
Defaults:$USER_NAME env_keep += "SYSTEMD_IN_CHROOT"
$USER_NAME ALL=(ALL:ALL) NOPASSWD: ALL
RULE
  install_paru
  install_shell
  run_in_target "$PACKAGE_HELPER" set-up "$USER_NAME" "${SETUP_PACKAGES[@]}"
  run_as_user systemctl --user enable "$KEYRING_SERVICE"
  install_hyprland_plugin
  if [[ $DOTFILES == hypr-dots ]]; then
    install_hypr_dots
  else
    run_as_user mkdir -p .config/hypr
    printf 'dofile("%s")\n' "$HYPRLAND_DEFAULTS" | run_as_user tee .config/hypr/hyprland.lua >/dev/null
  fi
  if [[ $KEYBOARD_LAYOUTS != us || -n $KEYBOARD_VARIANTS ]]; then
    run_as_user mkdir -p .config/hypr/settings
    printf 'hl.config({ input = { %s = "%s" } })\n' kb_layout "$KEYBOARD_LAYOUTS" kb_variant "$KEYBOARD_VARIANTS" |
      run_as_user tee .config/hypr/settings/keyboard.lua >/dev/null
  fi
  rm "$rule"
  if [[ -e $rule ]] || run_as_user sudo -k -n true 2>/dev/null; then
    fail "$USER_NAME can still use sudo without a password."
  fi
}

add_home_to_pam() {
  local file=$1
  local expected_count=$2
  local edited_text count
  if grep -q pam_proscenio_home.so "$file"; then
    return
  fi
  edited_text=$(awk '
    function print_rule(group, control, module) { printf "%-10s %-12s %s\n", group, control, module }
    $2 != "include" || $3 !~ /^system-(local-login|auth)$/ { print; next }
    $1 == "auth" && $3 == "system-local-login" {
      print_rule("auth", "requisite", "pam_faillock.so preauth")
      print
      print_rule("auth", "requisite", "pam_proscenio_home.so")
      next
    }
    $1 == "session" && $3 == "system-local-login" {
      print_rule("session", "requisite", "pam_proscenio_home.so")
      print
      print_rule("session", "requisite", "pam_proscenio_home.so")
      next
    }
    { print }
    $1 == "password" { print_rule("password", "optional", "pam_proscenio_home.so") }
  ' "$file")
  count=$(grep -c pam_proscenio_home.so <<<"$edited_text") || true
  [[ $count == "$expected_count" ]] ||
    fail "${file#"$TARGET"} does not have the lines to put pam_proscenio_home.so next to."
  echo "$edited_text" >"$file.partial"
  chmod --reference="$file" "$file.partial"
  mv "$file.partial" "$file"
}

configure_login() {
  local unit
  for unit in NetworkManager.service greetd.service; do
    run_in_target systemctl is-enabled "$unit" || fail "$unit is not enabled."
  done
  if has_home_partition; then
    configure_home
  fi
  echo "-password  optional     pam_oo7.so use_authtok" >>"$TARGET/etc/pam.d/passwd"
}

configure_home() {
  require_file /usr/lib/security/pam_proscenio_home.so
  mkdir -p "$TARGET/etc/proscenio/homes"
  cryptsetup luksUUID "$HOME_PARTITION" >"$TARGET/etc/proscenio/homes/$USER_NAME"
  add_home_to_pam "$TARGET/etc/pam.d/greetd" 3
  add_home_to_pam "$TARGET/etc/pam.d/login" 4
  add_home_to_pam "$TARGET/etc/pam.d/passwd" 1
}

require_file() {
  [[ -s $TARGET$1 ]] || fail "$1 is missing."
}

install_boot_loader() {
  local file
  if [[ $SECURE_BOOT == yes ]]; then
    run_in_target sbctl create-keys
  fi
  if [[ $SECURE_BOOT == yes ]] && ! is_eac_kernel; then
    run_in_target sbctl sign --save --output "$BOOT_LOADER.signed" "$BOOT_LOADER"
  fi
  run_in_target mkinitcpio -P
  require_file "$KERNEL_IMAGE"
  if ! bootctl install --root="$TARGET" --esp-path="$ESP_DIRECTORY" --variables=yes; then
    [[ $DISK_SPACE == installed ]] || fail "The boot loader could not be installed."
    bootctl install --root="$TARGET" --esp-path=/efi --variables=no
  fi
  for file in "${BOOT_LOADER_COPIES[@]}"; do
    require_file "$file"
  done
  if [[ -z $(find_boot_entries) ]]; then
    NOTES+=("The firmware did not take a boot entry. If another system starts, choose $DISK in the firmware's boot menu.")
  fi
}

are_boot_files_signed() {
  local signed_count
  local files=("$KERNEL_IMAGE" "${BOOT_LOADER_COPIES[@]}")
  if is_eac_kernel; then
    are_eac_files_signed
    return
  fi
  signed_count=$(SYSTEMD_ESP_PATH=/efi run_in_target sbctl verify --json "${files[@]}" |
    grep -c '"is_signed": 1') || true
  [[ $signed_count == "${#files[@]}" ]]
}

bind_system_to_secure_boot() {
  local name=secure-boot-binding.service
  # PCR 7 gets the value to bind to at the first start with Secure Boot on.
  cat >"$TARGET/etc/systemd/system/$name" <<UNIT
[Unit]
Description=Bind the system volume to Secure Boot
ConditionSecurity=uefi-secureboot

[Service]
Type=oneshot
ExecStart=/usr/bin/systemd-cryptenroll --unlock-tpm2-device=auto ${TPM_OPTIONS[*]} --tpm2-pcrs=7 --wipe-slot=tpm2 $SYSTEM_PARTITION
ExecStartPost=/usr/bin/systemctl disable $name

[Install]
WantedBy=multi-user.target
UNIT
  run_in_target systemctl enable "$name"
}

has_enrolled_keys() {
  local variable
  for variable in "$EFI_VARIABLES"/PK-*; do
    if [[ -e $variable && -e $TARGET$PLATFORM_KEY ]] && python3 -c 'import ssl, sys
from pathlib import Path
certificate = ssl.PEM_cert_to_DER_cert(Path(sys.argv[1]).read_text())
sys.exit(certificate not in Path(sys.argv[2]).read_bytes())' "$TARGET$PLATFORM_KEY" "$variable"; then
      return 0
    fi
  done
  return 1
}

configure_secure_boot() {
  if [[ $SECURE_BOOT == no ]]; then
    echo "Secure Boot is not set up."
    return
  fi
  if ! are_boot_files_signed; then
    NOTES+=("Secure Boot is not set up: not every boot file is signed. See: $SIGNATURE_CHECK")
    return
  fi
  if is_opened_by_tpm; then
    bind_system_to_secure_boot
  fi
  if has_enrolled_keys; then
    NOTES+=("Secure Boot: the keys are enrolled. If sudo sbctl status says it is off after the restart,
turn it on in the firmware.")
    return
  fi
  if is_in_setup_mode; then
    chattr -i "$EFI_VARIABLES"/{PK,KEK,db}-* 2>/dev/null || true
    if ! run_in_target sbctl enroll-keys "${ENROLLMENT_OPTIONS[@]}"; then
      NOTES+=("The firmware did not accept the Secure Boot keys, so Secure Boot is not set up.
To try again, run in the new system: sudo sbctl enroll-keys ${ENROLLMENT_OPTIONS[*]}
If it names immutable files, run sudo chattr -i on them first.")
      return
    fi
    NOTES+=("Secure Boot: the keys are enrolled. If sudo sbctl status says it is off after the restart,
turn it on in the firmware.")
    return
  fi
  NOTES+=("Secure Boot is prepared, two steps are left:
  1. In the firmware settings, delete the Secure Boot keys, which puts it into setup mode.
  2. In the new system, run: sudo sbctl enroll-keys ${ENROLLMENT_OPTIONS[*]}
     If it names immutable files, run sudo chattr -i on them first.
     Then restart and turn Secure Boot on in the firmware if it is still off.")
}

add_wifi_note() {
  local network_device
  network_device=$({ ip route show default && ip -6 route show default; } |
    awk '{ for (i = 1; i < NF; i++) if ($i == "dev") device = $(i + 1) } END { print device }') || true
  if [[ -e /sys/class/net/$network_device/phy80211 ]]; then
    NOTES+=("The new system does not know the Wi-Fi network yet, choose it in the desktop.")
  fi
}

install_system() {
  local answers_file=$1 interruption
  local entry
  exec {ORIGINAL_STDOUT}>&1 {ORIGINAL_STDERR}>&2
  (umask 0077 && : >"$LOG")
  exec > >(trap '' HUP TERM && exec tee -i "$LOG") 2>&1
  LOG_WRITER_PID=$!
  trap finish EXIT
  # Programs such as btrfs end normally after an interrupt, and the next step would then begin.
  trap 'exit 130' INT
  trap '' HUP

  start_step "Reading the answers"
  read_answers "$answers_file"
  exec </dev/null
  check_answers
  for entry in "${STEPS[@]}"; do
    interruption=
    if [[ $DISK_SPACE == installed ]]; then
      interruption=${STEP_INTERRUPTIONS[${entry##*:}]}
    fi
    start_step "${entry%:*}" "$interruption"
    "${entry##*:}"
  done
  STEP=
  if [[ $DISK_SPACE != installed ]]; then
    add_wifi_note
  fi
  install -m 600 "$LOG" "$TARGET/var/log/install-arch.log" || true
}

main() {
  local action=
  local answers_file=
  local is_dry_run=0
  while (($#)); do
    case $1 in
      --help)
        print_help
        return
        ;;
      --describe | --check-network | --list-steps | --list-conversion-steps | --list-resumption-steps | \
        --list-stranded-steps)
        action=${1#--}
        ;;
      --dry-run) is_dry_run=1 ;;
      --answers)
        (($# > 1)) || fail "$1 needs a file."
        answers_file=$2
        shift
        ;;
      *) fail "$1 is not an option, see --help." ;;
    esac
    shift
  done

  case $action in
    list-steps) printf '%s\n' "${STEPS[@]%:*}" ;;
    list-conversion-steps) list_interruptions "${CONVERSION_STEPS[@]}" ;;
    list-stranded-steps)
      set_stranded_interruptions
      list_interruptions "${CONVERSION_STEPS[@]}"
      ;;
    list-resumption-steps) list_interruptions "${RESUMPTION_STEPS[@]}" ;;
  esac
  if [[ $action == list-* ]]; then
    return
  fi
  if ((is_dry_run)); then
    source "$INSTALLER/dry-run.sh"
  fi
  check_machine
  case $action in
    describe) describe_computer ;;
    check-network) check_network ;;
    *)
      [[ -n $answers_file ]] || fail "Name an answers file, see --help."
      install_system "$answers_file"
      ;;
  esac
}

if [[ ${BASH_SOURCE[0]} == "$0" ]]; then
  main "$@"
fi
