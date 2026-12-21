SCRATCH=
TARGET=/nonexistent
LOG=/dev/null
SYSTEM_ROOT=/
COPIED_SYSTEM_FILES=(
  etc/fstab etc/kernel/cmdline etc/mkinitcpio.conf etc/mkinitcpio.conf.d etc/mkinitcpio.d etc/pam.d/greetd
  etc/pam.d/login etc/pam.d/passwd etc/passwd
)

print_command() {
  local argument
  local line=
  for argument in "$@"; do
    argument=${argument//"$TARGET"//mnt}
    argument=${argument//"$SCRATCH"//run/install-arch}
    case $argument in
      /dev/fd/*) argument=KEY ;;
      *[!A-Za-z0-9_./:=,@+-]*) printf -v argument %q "$argument" ;;
    esac
    line+=" $argument"
  done
  echo " $line" >&2
}

print_command_with_input() {
  print_command "$@"
  sed 's/^/      /' >&2
}

print_command_with_secret() {
  print_command "$@"
  cat >/dev/null
}

for name in blkdiscard bootctl btrfs chattr dd efibootmgr mkfs.btrfs mkfs.fat mount pacman pacman-key pacstrap swapon \
  sync sysctl systemctl systemd-cryptenroll systemd-cryptsetup udevadm umount; do
  eval "$name() { print_command $name \"\$@\"; }"
done

mv() {
  if [[ -e ${*: -2:1} ]]; then
    command mv "$@"
  else
    print_command mv "$@"
  fi
}

rm() {
  local path
  for path in "$@"; do
    case $path in
      "$SOURCE"/* | "$ESP_MOUNT"/*) print_command rm "$path" ;;
    esac
  done
  command rm "$@"
}

sfdisk() {
  if [[ $1 == --dump ]]; then
    command sfdisk "$@"
  else
    print_command_with_input sfdisk "$@"
  fi
}

cryptsetup() {
  if [[ $1 == luksUUID ]]; then
    echo "UUID_OF_${2##*/}"
  else
    print_command_with_secret cryptsetup "$@"
  fi
}

find_volume_key_id() {
  echo VOLUME_KEY_ID
}

blkid() {
  echo "UUID_OF_${*: -1}"
}

run_in_target() {
  print_command arch-chroot "$TARGET" "$@"
  cat >/dev/null
}

run_as_user() {
  print_command "$@"
  cat >/dev/null
  [[ $1 != sudo ]]
}

require_key() {
  echo "  check: $3 opens $1" >&2
}

reject_key() {
  echo "  check: $3 does not open $1" >&2
}

add_cachyos_repositories() {
  echo "  add the CachyOS repositories for ${2:-x86-64} to ${1#"$TARGET"}" >&2
}

write_cachyos_mirror_lists() {
  echo "  write the mirror lists of CachyOS to $1" >&2
}

add_omarchy_repository() {
  echo "  add the Omarchy repository to ${1#"$TARGET"}" >&2
}

write_omarchy_mirror_list() {
  echo "  write the mirror of Omarchy to ${1#"$TARGET"}" >&2
}

rank_mirrors() {
  echo "  rank the mirrors of the ISO" >&2
  if is_cachyos_kernel; then
    HAS_RANKED_CACHYOS_MIRRORS=1
  fi
}

timeout() {
  if [[ $2 == pacman-key ]]; then
    "${@:2}"
  else
    command timeout "$@"
  fi
}

add_home_to_pam() {
  echo "  add pam_proscenio_home.so to ${1#"$TARGET"}" >&2
}

find_boot_entries() {
  echo 0000
}

check_machine() { :; }
wait_for_partitions() { :; }
has_only_new_partitions() { :; }
require_file() { :; }
are_boot_files_signed() { :; }
is_disk_in_use() { return 1; }
getent() { :; }

has_usable_tpm() {
  [[ -e /dev/tpmrm0 ]]
}

read_partition_table() {
  local disk=${1##*/}
  local partition size start
  sfdisk --dump "$1" 2>/dev/null && return
  echo "label: $(lsblk -dnro PTTYPE "$1")"
  echo "first-lba: 2048"
  echo "last-lba: $(($(read_disk_bytes "$1") / $(read_sector_size "$1") - 34))"
  echo "sector-size: $(read_sector_size "$1")"
  for partition in "/sys/class/block/$disk/$disk"*; do
    if [[ -e $partition/start ]]; then
      start=$(($(<"$partition/start") * 512 / $(read_sector_size "$1")))
      size=$(($(<"$partition/size") * 512 / $(read_sector_size "$1")))
      echo "/dev/${partition##*/} : start= $start, size= $size"
    fi
  done
}

check_computer() {
  SCRATCH=$(mktemp -d)
  TARGET=$SCRATCH/target
  HOME_DIRECTORY=$TARGET/home/${USER_NAME:-}
  TABLE_BACKUP=$SCRATCH/partition-table.dump
  mkdir -p "$TARGET"/etc/{pam.d,skel,sudoers.d,systemd/system,ufw} "$TARGET/var/log"
  if [[ $DISK_SPACE != installed ]] && has_application print; then
    echo "hosts: files dns" >"$TARGET/etc/nsswitch.conf"
  fi
  if [[ $DISK_SPACE != installed ]] && has_application firewall; then
    echo "ENABLED=no" >"$TARGET/etc/ufw/ufw.conf"
  fi
  if is_eac_kernel; then
    check_eac_requirements
  fi
  if is_omarchy_kernel; then
    OMARCHY_DIRECTORY=$SCRATCH/omarchy
    OMARCHY_PACMAN_CONFIG=$OMARCHY_DIRECTORY/pacman.conf
    check_omarchy_packages
    return
  fi
  rank_mirrors
  if is_cachyos_kernel; then
    CACHYOS_DIRECTORY=$SCRATCH/cachyos
    CACHYOS_PACMAN_CONFIG=$CACHYOS_DIRECTORY/pacman.conf
    check_cachyos_packages
  fi
}

find_disk_layout() {
  local type uuid start size number
  local partitions=()
  local sector_size
  sector_size=$(read_sector_size "$1")
  [[ $(findmnt -nvo SOURCE /) == "$1"* ]] ||
    reject "A dry run only shows the conversion of the system that is running." >&2 || return
  while read -r type uuid start size number; do
    if [[ $type == part ]]; then
      partitions+=("$uuid $number $((size / sector_size)) $((start * 512 / sector_size))")
    fi
  done < <(lsblk -bnro TYPE,PARTUUID,START,SIZE,PARTN "$1")
  ((${#partitions[@]} == 2)) || reject "The disk has ${#partitions[@]} partitions instead of two." >&2 || return
  read -r uuid _ <<<"${partitions[0]}"
  read -r type number size start <<<"${partitions[1]}"
  echo "untouched $uuid $type $number $size - 0 $start $size"
}

inspect_installed_system() {
  local used_bytes system_bytes
  local swap_bytes=0
  local has_sbctl=false
  if [[ -e /swap/swapfile ]]; then
    swap_bytes=$(stat --format=%s /swap/swapfile)
  fi
  used_bytes=$(($(df --output=used --block-size=1 / | tail -n 1) - swap_bytes))
  system_bytes=$({ du -sxc --block-size=1 /usr /var /etc /opt 2>/dev/null || true; } | awk 'END { print $1 }')
  if [[ -e /usr/bin/sbctl ]]; then
    has_sbctl=true
  fi
  printf '{"user_name": "%s", "space_bytes": %s, "used_bytes": %s, "system_bytes": %s, ' \
    "$(id -un)" "$((SPACE_SECTORS * SECTOR_SIZE))" "$used_bytes" "$system_bytes"
  printf '"swap_gib": %s, "has_sbctl": %s}\n' "$((swap_bytes / GIB))" "$has_sbctl"
}

list_own_sources() {
  findmnt --tab-file "$SOURCE/@/etc/fstab" --noheadings --raw --output SOURCE --target / || true
  findmnt --tab-file "$SOURCE/@/etc/fstab" --noheadings --raw --output SOURCE --target /boot || true
  findmnt --tab-file "$SOURCE/@/etc/fstab" --noheadings --raw --output SOURCE --target /var/log || true
}

check_user_password() { :; }
require_home_sectors() { :; }
require_image_options() { :; }

remove_old_kernel() {
  echo "  remove the kernel files from /mnt/efi that are in /mnt/boot" >&2
}

require_home_owner() { :; }

read_superblock_field() {
  echo 1
}

read_file_system_bytes() {
  echo "$wanted_bytes"
}

require_copying_layout() {
  PHASE=copying
  SYSTEM_NUMBER=3
  SYSTEM_PARTITION=/dev/disk/by-partuuid/$SYSTEM_UUID
}

is_home_head_stale() {
  return 1
}

claim_computer() {
  local file
  check_computer
  SOURCE=$SCRATCH/source
  ESP_MOUNT=$SCRATCH/esp
  WORK_DIRECTORY=$SCRATCH
  KEY_FILE=$SCRATCH/key
  mkdir -p "$SOURCE"/@{,home,log,pkg} "$ESP_MOUNT/EFI/Linux" "$TARGET$STATE_DIRECTORY"
  echo "$HOME_UUID" >"$ESP_MOUNT/EFI/Linux/old.efi"
  for file in "${COPIED_SYSTEM_FILES[@]}"; do
    if [[ -e $SYSTEM_ROOT/$file ]]; then
      (cd "$SYSTEM_ROOT" && cp -r --parents "$file" "$SOURCE/@/" && cp -r --parents "$file" "$TARGET/")
    fi
  done
  sed 's/:.*/:$y$dry-run::::::/' "$TARGET/etc/passwd" >"$TARGET/etc/shadow"
}

copy_files() {
  print_command cp --archive --no-target-directory "$@"
}

find_copy_differences() {
  print_command rsync --checksum --dry-run "$@"
}

copy_old_kernel() {
  echo "  copy the kernel from the EFI system partition to /mnt/boot" >&2
  mkdir -p "$TARGET/boot"
}

require_esp_space() { :; }

fill_home_subvolume() {
  echo "  move the files of /home/$USER_NAME to the root of $HOME_SUBVOLUME and link the moved disks" >&2
}

compare_homes() {
  echo "  check: $HOME_SUBVOLUME has everything that the old home has" >&2
}

save_home_head() {
  mkdir -p "$(dirname "$TARGET$HEAD_IMAGE")"
  echo "  save the first $HEAD_MIB MiB of $HOME_PARTITION to $HEAD_IMAGE" >&2
  : >"$TARGET$HEAD_IMAGE"
}

set_phase() {
  print_command sfdisk --no-tell-kernel --part-label "$DISK" "$SYSTEM_NUMBER" "System ($1)"
  PHASE=$1
}

read_home_metadata() {
  echo '{"keyslots": {"0": {}}, "tokens": {}}'
}

read_encryption_state() {
  if [[ -e $TARGET$HEAD_IMAGE ]]; then
    echo none
  else
    echo done
  fi
}

print_rewritten_files() {
  local file
  for file in etc/fstab etc/kernel/cmdline etc/mkinitcpio.conf.d/zz-install-arch.conf "$PRESET"; do
    if [[ -f $TARGET/$file ]]; then
      printf '\n  /mnt/%s\n' "$file"
      sed 's/^/      /' "$TARGET/$file"
    fi
  done
}

release_target() {
  if [[ -z $SCRATCH ]]; then
    return
  fi
  printf '\n==> Files the installer writes\n'
  find "$TARGET" -type f -printf '  /mnt/%P\n' | sort
  if [[ $DISK_SPACE == installed ]]; then
    print_rewritten_files
  fi
  rm -r "$SCRATCH"
}

print_outcome() {
  echo "Nothing was changed, the commands above were only printed."
}
