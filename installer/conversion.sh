WORK_DIRECTORY=/run/install-arch
SOURCE=$WORK_DIRECTORY/source
ESP_MOUNT=$WORK_DIRECTORY/esp
KEY_FILE=$WORK_DIRECTORY/key
STATE_DIRECTORY=/var/lib/install-arch
HEAD_IMAGE=$STATE_DIRECTORY/home-head.img
SECURE_BOOT_ANSWER=$STATE_DIRECTORY/secure-boot
DAMAGE_REPORT=$STATE_DIRECTORY/damage-report
STRANDED_MARKER=.install-arch-stranded
HEAD_MIB=32
SHRINK_MARGIN_MIB=64
MIN_BOOT_LOADER_MIB=4
KERNEL_FILES=(-maxdepth 1 -type f "(" -name "vmlinuz-*" -o -name "initramfs-*.img" -o -name "*-ucode.img" ")")
CONVERSION_STEPS=(
  "Checking the computer:check_converted_computer"
  "Reading every block of the old system:scrub_old_system"
  "Making room for the new system partition:make_room"
  "Encrypting the new system partition:encrypt_new_system"
  "Copying the system, which takes a while:copy_system"
  "Comparing the copy with the original:compare_copy"
  "Setting up the copied system:configure_copied_system"
  "Preparing the home:prepare_home"
  "Encrypting the home, which takes long:encrypt_home"
  "Checking the encrypted home:check_home"
  "Installing the boot loader:install_new_boot_loader"
  "Setting up Secure Boot:configure_secure_boot"
  "Removing the old system:remove_old_system"
)
RESUMPTION_STEPS=(
  "Opening the encrypted system:open_converted_system"
  "${CONVERSION_STEPS[@]:8}"
)
UNCHANGED_INTERRUPTION="An interruption is harmless: nothing has been changed."
STRANDED_INTERRUPTION="An interruption loses no file, and the installer begins anew. The old system does not start any \
more since the last run."
HARMLESS_INTERRUPTION="An interruption is harmless: the old system loses nothing but its swap file, and the \
installer begins anew."
RESUMED_INTERRUPTION="An interruption loses no data, but only the ISO may start: the installer there goes on with \
the recovery key, or begins anew if the encryption had not started."
COMPLETED_INTERRUPTION="An interruption is harmless: the installer on the ISO finishes with the recovery key. Turn \
Secure Boot off in the firmware if the ISO does not start."
declare -A STEP_INTERRUPTIONS=(
  [check_converted_computer]=$UNCHANGED_INTERRUPTION
  [scrub_old_system]=$UNCHANGED_INTERRUPTION
  [make_room]=$HARMLESS_INTERRUPTION
  [encrypt_new_system]=$HARMLESS_INTERRUPTION
  [copy_system]=$HARMLESS_INTERRUPTION
  [compare_copy]=$HARMLESS_INTERRUPTION
  [configure_copied_system]=$HARMLESS_INTERRUPTION
  [prepare_home]=$HARMLESS_INTERRUPTION
  [open_converted_system]=$RESUMED_INTERRUPTION
  [encrypt_home]=$RESUMED_INTERRUPTION
  [check_home]=$RESUMED_INTERRUPTION
  [install_new_boot_loader]=$RESUMED_INTERRUPTION
  [configure_secure_boot]=$COMPLETED_INTERRUPTION
  [remove_old_system]=$COMPLETED_INTERRUPTION
)

PHASE=
PRESET=

set_stranded_interruptions() {
  local entry
  for entry in "${CONVERSION_STEPS[@]:0:8}"; do
    STEP_INTERRUPTIONS[${entry##*:}]=$STRANDED_INTERRUPTION
  done
}

list_interruptions() {
  local entry
  for entry in "$@"; do
    printf '%s\t%s\n' "${entry%:*}" "${STEP_INTERRUPTIONS[${entry##*:}]}"
  done
}

run_conversion_tool() {
  python3 -B "$INSTALLER/conversion.py" "$@"
}

find_disk_layout() {
  local table node kind
  local contents=()
  table=$(sfdisk --json "$1" 2>/dev/null) || reject "The disk has no partition table." >&2 || return
  while read -r node kind; do
    if [[ $kind == part ]]; then
      contents+=("$node=$(blkid --probe --match-tag TYPE --output value "$node" || true)")
    fi
  done < <(lsblk -nrpo NAME,TYPE "$1")
  run_conversion_tool layout "${contents[@]}" <<<"$table"
}

read_disk_layout() {
  local layout
  [[ ! -e $EFI_VARIABLES/HibernateLocation-8cf2644b-4b0b-428f-9387-6d876050dc67 ]] ||
    reject "A system on this computer is hibernated. Start it and shut it down." >&2 || return
  layout=$(find_disk_layout "$DISK") || return
  read -r PHASE ESP_UUID HOME_UUID HOME_NUMBER HOME_SECTORS SYSTEM_UUID SYSTEM_NUMBER SPACE_START SPACE_SECTORS \
    <<<"$layout"
  ESP_PARTITION=/dev/disk/by-partuuid/$ESP_UUID
  HOME_PARTITION=/dev/disk/by-partuuid/$HOME_UUID
  SYSTEM_PARTITION=/dev/disk/by-partuuid/$SYSTEM_UUID
  SECTOR_SIZE=$(read_sector_size "$DISK")
  require_unique_identifiers
}

require_unique_identifiers() {
  local devices identifier file_system_uuid count
  devices=$(lsblk --noheadings --raw --output PARTUUID,UUID) || return
  file_system_uuid=$(blkid --match-tag UUID --output value "$HOME_PARTITION" || true)
  for identifier in "$ESP_UUID" "$HOME_UUID" "$SYSTEM_UUID" "$file_system_uuid"; do
    count=$(tr ' ' '\n' <<<"$devices" | grep -cixF -e "${identifier:--}" || true)
    ((count <= 1)) ||
      reject "Another disk is a copy of this one or holds a part of its file system. Detach a copy first." >&2 ||
      return
  done
}

is_conversion_started() {
  [[ $PHASE == encrypting || $PHASE == finishing ]]
}

mount_source() {
  mount --mkdir -o "$1,subvol=/" "$2" "$SOURCE"
}

release_source() {
  if mountpoint -q "$SOURCE"; then
    umount "$SOURCE"
  fi
}

list_own_sources() {
  blkid --output export "$ESP_PARTITION" || return
  blkid --output export "$HOME_PARTITION" || return
  if [[ -n ${HOME_MAPPING:-} && -e /dev/mapper/$HOME_MAPPING ]]; then
    blkid --output export "/dev/mapper/$HOME_MAPPING"
  fi
}

measure_system_bytes() {
  du --summarize --total --block-size=1 --exclude="$1/@/swap/swapfile" "$1/@" "$1/@log" "$1/@pkg" |
    awk 'END { print $1 }'
}

inspect_installed_system() {
  local subvolumes used_bytes system_bytes system can_start
  local has_enrolled_keys=no
  local status=1
  [[ $(read_superblock_field "$HOME_PARTITION" num_devices) == 1 ]] ||
    reject "The btrfs file system has more than one device." >&2 || return
  # Writing to the file system of a hibernated system destroys it, and even a read-only mount replays the log.
  mount_source ro,rescue=nologreplay "$HOME_PARTITION" ||
    reject "The btrfs partition could not be mounted." >&2 || return
  if (TARGET=$SOURCE/@ && has_enrolled_keys); then
    has_enrolled_keys=yes
  fi
  if subvolumes=$(btrfs subvolume list "$SOURCE") &&
    used_bytes=$(btrfs filesystem usage --raw "$SOURCE" | awk '$1 == "Used:" { print $2; exit }') &&
    system_bytes=$(measure_system_bytes "$SOURCE") &&
    system=$(list_own_sources | run_conversion_tool system "$SOURCE" "$subvolumes" "$PHASE" "$has_enrolled_keys" \
      "$used_bytes" "$system_bytes" $((SPACE_SECTORS * SECTOR_SIZE))) &&
    can_start=$(check_old_image) &&
    check_pam_files "$SOURCE/@"; then
    echo "${system/"\"can_start\": true"/"\"can_start\": $can_start"}"
    status=0
  fi
  umount "$SOURCE" || return
  return "$status"
}

check_old_image() {
  local old_image old_files
  local is_present=0
  find_kernel_image "$SOURCE/@" || return
  mount --mkdir -o ro "$ESP_PARTITION" "$ESP_MOUNT" || return
  old_image=$ESP_MOUNT${KERNEL_IMAGE#/efi}
  old_files=$(find_old_boot_files "$ESP_MOUNT")
  if [[ -e $old_image ]]; then
    is_present=1
  fi
  umount "$ESP_MOUNT" || return
  if ((is_present)); then
    echo true
    grep -xF "$old_image" <<<"$old_files" >/dev/null ||
      reject "The kernel image does not name its partition. Put root=UUID=... into /etc/kernel/cmdline and run" \
        "sudo mkinitcpio -P." >&2
  else
    echo false
    [[ $PHASE == copying || -e $SOURCE/$STRANDED_MARKER ]] ||
      reject "The EFI system partition has no ${KERNEL_IMAGE#/efi/}." >&2
  fi
}

check_pam_files() {
  local directory entry
  local status=0
  directory=$(mktemp -d /run/install-arch.XXXXXX) || return
  for entry in greetd:3 login:4 passwd:1; do
    if ! install -D --target-directory="$directory/etc/pam.d" "$1/etc/pam.d/${entry%:*}" ||
      ! (TARGET=$directory add_home_to_pam "$directory/etc/pam.d/${entry%:*}" "${entry#*:}"); then
      status=1
      break
    fi
  done
  rm -r "$directory"
  return "$status"
}

describe_installed_system() {
  local system
  lsblk -nro FSTYPE,PARTLABEL "/dev/$1" |
    grep -E '^btrfs |System.*(copying|encrypting|finishing)' >/dev/null || return 0
  if ! system=$(
    trap 'for directory in "$SOURCE" "$ESP_MOUNT"; do
      if mountpoint -q "$directory"; then umount "$directory"; fi
    done' EXIT
    DISK=/dev/$1
    read_disk_layout 2>&1 || exit
    if is_conversion_started; then
      echo '{"is_started": true}'
    else
      inspect_installed_system 2>&1
    fi
  ); then
    system=$(python3 -c 'import json, sys; print(json.dumps({"reason": sys.argv[1]}))' "$(tail -n 1 <<<"$system")")
  fi
  printf 'system\t%s\t%s\n' "$1" "$(tail -n 1 <<<"$system")"
}

check_user_password() {
  printf '%s\n%s' "$1" "$USER_PASSWORD" | run_conversion_tool check-password ||
    fail "USER_PASSWORD: This is not the password that logs $USER_NAME in."
}

set_user() {
  USER_NAME=$1
  HOME_MAPPING=home-$USER_NAME
  HOME_DIRECTORY=$TARGET/home/$USER_NAME
  HOME_SUBVOLUME=@home-$USER_NAME
  HOME_MOUNT_OPTIONS+=,subvol=/$HOME_SUBVOLUME
  [[ ! -e /dev/mapper/$HOME_MAPPING ]] || fail "/dev/mapper/$HOME_MAPPING is in use. Close it, or restart the ISO."
  TARGET_MAPPINGS=("$HOME_MAPPING" "$SYSTEM_MAPPING")
}

check_conversion_answers() {
  local system account password_hash has_sbctl has_keys can_start
  mapfile -t DISKS < <(find_disks)
  TARGET_MAPPINGS=("$SYSTEM_MAPPING")
  DISK=${DISK#/dev/}
  check_answer DISK is_disk_name
  check_answer USER_PASSWORD is_password
  check_answer SECURE_BOOT is_yes_or_no
  check_answer RECOVERY_KEY is_recovery_key
  DISK=/dev/$DISK
  ENCRYPTION=home
  read_disk_layout || fail "DISK: The system on $DISK cannot be converted."
  if is_conversion_started; then
    STEPS=("${RESUMPTION_STEPS[@]}")
    can_open_volume "$SYSTEM_PARTITION" "$RECOVERY_KEY" ||
      fail "RECOVERY_KEY: It does not open the system partition. Use the one that was shown before the conversion."
    return
  fi

  STEPS=("${CONVERSION_STEPS[@]}")
  check_answer SYSTEM_GIB is_size
  check_answer SWAP_GIB is_size
  system=$(inspect_installed_system) || fail "DISK: The system on $DISK cannot be converted."
  run_conversion_tool check-sizes "$SYSTEM_GIB" "$SWAP_GIB" <<<"$system" || fail "SYSTEM_GIB: The size does not fit."
  account=$(python3 -c 'import json, sys; print(*map(json.load(sys.stdin).get, sys.argv[1:]))' \
    user_name password_hash has_sbctl has_enrolled_keys can_start <<<"$system")
  read -r USER_NAME password_hash has_sbctl has_keys can_start <<<"$account"
  if [[ $can_start == False ]]; then
    set_stranded_interruptions
  fi
  check_user_password "$password_hash"
  set_user "$USER_NAME"
  [[ $SECURE_BOOT == yes || $has_keys != True ]] ||
    fail "SECURE_BOOT: The firmware has the keys of this system, so its boot files have to stay signed. Use yes."
  [[ $SECURE_BOOT == no || $has_sbctl == True ]] ||
    fail "SECURE_BOOT: It needs a package, run sudo pacman -S sbctl in the installed system first."
}

check_converted_computer() {
  claim_computer
  has_usable_tpm || fail "The TPM 2 could not open a test volume. Nothing was changed."
}

scrub() {
  btrfs scrub start -B -r "$SOURCE"
}

scrub_old_system() {
  local status=0
  mount_source ro "$HOME_PARTITION"
  scrub || status=$?
  ((status != 3)) ||
    fail "The old system has blocks that cannot be read or do not match their checksum, journalctl -k names them."
  ((status == 0)) || fail "The check of the old system did not finish."
  umount "$SOURCE"
  # The encryption also reads the free space, which a scrub skips, and cannot get past a bad sector there.
  dd if="$HOME_PARTITION" of=/dev/null bs=16M iflag=direct ||
    fail "$HOME_PARTITION has sectors that cannot be read. Replace the disk."
}

resize_home_partition() {
  echo ", $1" | sfdisk --wipe never --wipe-partitions never --partno "$HOME_NUMBER" "$DISK"
  udevadm settle
  require_home_sectors "$1"
}

require_home_sectors() {
  [[ $(blockdev --getsize64 "$HOME_PARTITION") == $(($1 * SECTOR_SIZE)) ]] ||
    fail "The second partition of $DISK did not get its new size."
}

require_copying_layout() {
  read_disk_layout
  [[ $PHASE == copying && $HOME_SECTORS == "$1" ]] || fail "The partition table is not the expected one."
}

read_superblock_field() {
  btrfs inspect-internal dump-super "$1" | awk -v name="$2" '$1 == name { print $2 }'
}

read_file_system_bytes() {
  read_superblock_field "$1" dev_item.total_bytes
}

make_room() {
  local subvolume file_system_bytes device_id
  local alignment=$((MIB / SECTOR_SIZE))
  local space_end=$((SPACE_START + SPACE_SECTORS))
  local system_start=$(((space_end - SYSTEM_GIB * GIB / SECTOR_SIZE) / alignment * alignment))
  local home_sectors=$((system_start - SPACE_START))
  local wanted_bytes=$((home_sectors * SECTOR_SIZE - SHRINK_MARGIN_MIB * MIB))
  mount_source noatime "$HOME_PARTITION"
  rm -f "$SOURCE/@/swap/swapfile"
  for subvolume in "$SOURCE/$HOME_SUBVOLUME" "$SOURCE/$HOME_SUBVOLUME.partial"; do
    if [[ -e $subvolume ]]; then
      btrfs subvolume delete --commit-after "$subvolume"
    fi
  done
  umount "$SOURCE"

  if ((SYSTEM_NUMBER)); then
    sfdisk --wipe never --delete "$DISK" "$SYSTEM_NUMBER"
    udevadm settle
  fi
  if ((HOME_SECTORS < home_sectors)); then
    resize_home_partition "$home_sectors"
  fi
  mount_source noatime "$HOME_PARTITION"
  device_id=$(read_superblock_field "$HOME_PARTITION" dev_item.devid)
  btrfs filesystem resize "$device_id:$wanted_bytes" "$SOURCE" ||
    fail "btrfs could not free the end of its partition. Choose a smaller system, or free some space first."
  umount "$SOURCE"
  file_system_bytes=$(read_file_system_bytes "$HOME_PARTITION")
  [[ $file_system_bytes == "$wanted_bytes" ]] ||
    fail "The file system has $file_system_bytes bytes instead of $wanted_bytes, the partition stays as it is."
  if ((HOME_SECTORS > home_sectors)); then
    resize_home_partition "$home_sectors"
  fi

  SYSTEM_UUID=$(uuidgen)
  echo "start=$system_start, size=$((space_end - system_start)), type=$LUKS_TYPE, uuid=$SYSTEM_UUID," \
    "name=\"System (copying)\"" |
    sfdisk --append --wipe never --wipe-partitions always "$DISK"
  NEW_PARTITION_UUIDS=("$SYSTEM_UUID")
  wait_for_partitions
  require_copying_layout "$home_sectors"
}

encrypt_new_system() {
  # The partition still holds files of the old system in the clear.
  blkdiscard --zeroout "$SYSTEM_PARTITION"
  encrypt_volume "$SYSTEM_PARTITION" "$SYSTEM_MAPPING" tpm
}

copy_files() {
  run_conversion_tool create-no-cow-entries "$1" "$2"
  cp --archive --no-target-directory "$1" "$2"
}

copy_system() {
  local entry
  local separate_entries=(@log:/var/log @pkg:/var/cache/pacman/pkg)
  create_system_volume
  mount_source ro "$HOME_PARTITION"
  # The old @ can hold files below these two mount points, which must not end up in the mounted volumes.
  umount "$TARGET/var/log" "$TARGET/var/cache/pacman/pkg"
  copy_files "$SOURCE/@" "$TARGET"
  mount_subvolumes "${separate_entries[@]}"
  for entry in "${separate_entries[@]}"; do
    copy_files "$SOURCE/${entry%%:*}" "$TARGET${entry#*:}"
  done
}

find_copy_differences() {
  rsync --archive --hard-links --acls --xattrs --numeric-ids --omit-dir-times --checksum --dry-run \
    --itemize-changes "$@"
}

compare_copy() {
  local differences
  sync --file-system "$TARGET"
  sysctl --write vm.drop_caches=3
  differences=$(
    find_copy_differences --exclude=/swap --exclude=/var/log --exclude=/var/cache/pacman/pkg "$SOURCE/@/" "$TARGET/" &&
      find_copy_differences "$SOURCE/@log/" "$TARGET/var/log/" &&
      find_copy_differences "$SOURCE/@pkg/" "$TARGET/var/cache/pacman/pkg/"
  ) || fail "The copy could not be compared with the original. $differences"
  [[ -z $differences ]] || fail "The copy differs from the original:"$'\n'"$(head -n 20 <<<"$differences")"
}

copy_old_kernel() {
  find "$ESP_MOUNT" "${KERNEL_FILES[@]}" \
    -exec cp --no-preserve=mode,ownership --target-directory="$TARGET/boot" {} +
}

find_old_boot_files() {
  local file_system_uuid
  file_system_uuid=$(blkid --match-tag UUID --output value "$HOME_PARTITION") || return
  [[ -n $file_system_uuid && -n $HOME_UUID ]] || return
  grep -rlFi -e "$file_system_uuid" -e "$HOME_UUID" "$1/EFI/Linux" "$1/loader/entries" 2>/dev/null || true
}

find_kernel_image() {
  local names
  names=$(run_conversion_tool kernel-image "$1") || return
  read -r PRESET KERNEL_IMAGE <<<"$names"
}

require_esp_space() {
  local available_bytes new_bytes old_files
  local old_bytes=0
  old_files=$(find_old_boot_files "$ESP_MOUNT")
  if [[ -n $old_files ]]; then
    old_bytes=$(xargs -d '\n' du --total --bytes <<<"$old_files" | awk 'END { print $1 }')
  fi
  available_bytes=$(df --output=avail --block-size=1 "$ESP_MOUNT" | tail -n 1)
  new_bytes=$(du --summarize --bytes "$TARGET/efi/EFI" | cut -f 1)
  ((available_bytes + old_bytes > new_bytes + MIN_BOOT_LOADER_MIB * MIB)) ||
    fail "The EFI system partition is too small for the new kernel image of $((new_bytes / MIB)) MiB."
}

require_image_options() {
  local volume_uuid image files
  volume_uuid=$(cryptsetup luksUUID "$SYSTEM_PARTITION")
  for image in "$TARGET"/efi/EFI/Linux/*.efi; do
    grep -qaF "rd.luks.name=$volume_uuid=$SYSTEM_MAPPING" "$image" ||
      fail "${image#"$TARGET"} does not name the encrypted system partition."
    files=$(run_in_target lsinitcpio "${image#"$TARGET"}")
    grep "/systemd-cryptsetup$" <<<"$files" >/dev/null ||
      fail "${image#"$TARGET"} cannot open the encrypted system partition: the hook sd-encrypt is missing in it."
  done
}

configure_copied_system() {
  local root=$SOURCE/@
  local system_entries root_options
  find_kernel_image "$root"
  mount --mkdir -o ro "$ESP_PARTITION" "$ESP_MOUNT"
  copy_old_kernel
  mkdir -p "$TARGET/etc/mkinitcpio.conf.d" "$TARGET/efi/EFI/Linux"
  system_entries=$(write_fstab)
  list_own_sources | run_conversion_tool fstab "$root/etc/fstab" "$system_entries" "/home/$USER_NAME" \
    >"$TARGET/etc/fstab"
  root_options=$(format_root_options)
  run_conversion_tool command-line "$root" "$root_options" >"$TARGET/etc/kernel/cmdline"
  run_conversion_tool hooks "$root" >"$TARGET/etc/mkinitcpio.conf.d/zz-install-arch.conf"
  run_conversion_tool preset "$root/$PRESET" >"$TARGET/$PRESET"
  rm -f "$TARGET/var/lib/systemd/linger/$USER_NAME"
  if [[ -e $TARGET/var/lib/sbctl/files.json ]]; then
    sed -i 's|"/boot/EFI/|"/efi/EFI/|g' "$TARGET/var/lib/sbctl/files.json"
  fi
  mkdir -p "$TARGET$STATE_DIRECTORY"
  echo "$SECURE_BOOT" >"$TARGET$SECURE_BOOT_ANSWER"

  # This image only proves that one can be built, the ESP stays as it is until the old system is given up.
  run_in_target mkinitcpio -P
  require_file "$KERNEL_IMAGE"
  require_image_options
  if [[ $SECURE_BOOT == yes ]]; then
    run_in_target sbctl create-keys
    run_in_target sbctl sign "$KERNEL_IMAGE"
  fi
  require_esp_space
  rm -r "$TARGET/efi/EFI"
  umount "$ESP_MOUNT"
  umount "$SOURCE"
}

compare_homes() {
  list_own_sources |
    run_conversion_tool compare-homes "$SOURCE/@home/$USER_NAME" "$1" "$USER_NAME" "$SOURCE/@/etc/fstab"
}

fill_home_subvolume() {
  list_own_sources | run_conversion_tool prepare-home "$1" "$USER_NAME" "$SOURCE/@/etc/fstab"
}

prepare_home() {
  local subvolume=$SOURCE/$HOME_SUBVOLUME
  mount_source noatime "$HOME_PARTITION"
  btrfs subvolume snapshot "$SOURCE/@home" "$subvolume.partial"
  fill_home_subvolume "$subvolume.partial"
  compare_homes "$subvolume.partial"
  mv --no-target-directory "$subvolume.partial" "$subvolume"
  umount "$SOURCE"
}

set_phase() {
  sfdisk --no-tell-kernel --part-label "$DISK" "$SYSTEM_NUMBER" "System ($1)"
  [[ $(sfdisk --part-label "$DISK" "$SYSTEM_NUMBER") == "System ($1)" ]] ||
    fail "The state of the conversion could not be written to the partition table."
  PHASE=$1
}

remove_old_boot_files() {
  local old_files path
  mount_source noatime "$HOME_PARTITION"
  touch "$SOURCE/$STRANDED_MARKER"
  umount "$SOURCE"
  mount --mkdir -o umask=0077 "$ESP_PARTITION" "$ESP_MOUNT"
  old_files=$(find_old_boot_files "$ESP_MOUNT")
  if [[ -n $old_files ]]; then
    while IFS= read -r path; do
      rm "$path"
    done <<<"$old_files"
  fi
  umount "$ESP_MOUNT"
}

save_home_head() {
  local image=$TARGET$HEAD_IMAGE
  blockdev --flushbufs "$HOME_PARTITION"
  (
    umask 0077
    dd if="$HOME_PARTITION" of="$image.partial" bs=1M count="$HEAD_MIB" iflag=direct,fullblock conv=fsync
  )
  [[ $(stat --format=%s "$image.partial") == $((HEAD_MIB * MIB)) ]] || fail "The start of the home was not saved."
  mv "$image.partial" "$image"
  sync --file-system "$image"
}

read_home_metadata() {
  cryptsetup luksDump --dump-json-metadata "$HOME_PARTITION"
}

read_encryption_state() {
  if cryptsetup isLuks "$HOME_PARTITION"; then
    read_home_metadata | run_conversion_tool encryption-state
  else
    echo none
  fi
}

write_key_file() {
  mkdir -p "$WORK_DIRECTORY"
  (umask 0077 && printf '%s' "$RECOVERY_KEY" >"$KEY_FILE")
}

read_superblock_generation() {
  od -An -v -tx1 -w16 -j $((64 * 1024 + 64)) -N 16 "$1"
}

is_home_head_stale() {
  local home_generation image_generation
  home_generation=$(read_superblock_generation "$HOME_PARTITION") || fail "$HOME_PARTITION could not be read."
  image_generation=$(read_superblock_generation "$TARGET$HEAD_IMAGE") || fail "The saved start could not be read."
  [[ $home_generation == " 5f 42 48 52 66 53 5f 4d "* && $home_generation != "$image_generation" ]]
}

initialize_home_encryption() {
  # An interrupted start leaves a half written header over the first blocks, which the image still has.
  dd if="$TARGET$HEAD_IMAGE" of="$HOME_PARTITION" bs=1M oflag=direct conv=fsync,notrunc
  cryptsetup reencrypt --encrypt --init-only --batch-mode --type luks2 --pbkdf argon2id \
    --reduce-device-size "${HEAD_MIB}M" --resilience checksum --key-file "$KEY_FILE" "$HOME_PARTITION"
  require_key "$HOME_PARTITION" "$RECOVERY_KEY" "The recovery key"
}

encrypt_home() {
  local state
  write_key_file
  if [[ $PHASE == finishing ]]; then
    echo "The home is encrypted already."
    return
  fi
  if [[ $PHASE == copying ]]; then
    # In this order the old system never starts again once the image exists, so the image cannot get stale.
    remove_old_boot_files
    save_home_head
    set_phase encrypting
  fi
  state=$(read_encryption_state)
  if [[ -e $TARGET$HEAD_IMAGE ]]; then
    if [[ $state == none ]] && is_home_head_stale; then
      set_phase copying
      fail "The old system ran after the installer had stopped. Run the installer again, it begins anew."
    fi
    if [[ $state == none || $state == initialized ]]; then
      initialize_home_encryption
      state=initialized
    fi
    rm "$TARGET$HEAD_IMAGE"
    sync --file-system "$TARGET"
  fi
  [[ $state != none ]] || fail "$HOME_PARTITION has no LUKS header and was left alone."
  if [[ $state != "done" ]]; then
    cryptsetup repair --batch-mode --key-file "$KEY_FILE" "$HOME_PARTITION"
    cryptsetup reencrypt --resume-only --key-file "$KEY_FILE" --progress-frequency 5 "$HOME_PARTITION"
    state=$(read_encryption_state)
  fi
  [[ $state == "done" ]] || fail "The encryption of the home did not finish."
}

enroll_home_keys() {
  local metadata slots tokens entry recovery_slot=0
  require_key "$HOME_PARTITION" "$RECOVERY_KEY" "The recovery key"
  metadata=$(read_home_metadata)
  slots=$(run_conversion_tool key-slots <<<"$metadata")
  tokens=$(run_conversion_tool tokens <<<"$metadata")
  for entry in $tokens; do
    cryptsetup token remove --token-id "$entry" "$HOME_PARTITION"
  done
  for entry in $slots; do
    if [[ $entry != "$recovery_slot" ]]; then
      cryptsetup luksKillSlot --batch-mode --key-file "$KEY_FILE" "$HOME_PARTITION" "$entry"
    fi
  done
  import_recovery_token "$HOME_PARTITION" "$recovery_slot"
  enroll_tpm_with_password "$HOME_PARTITION" "$RECOVERY_KEY"
  reject_key "$HOME_PARTITION" "$USER_PASSWORD" "The password, without the TPM,"
}

check_home() {
  local report=$TARGET$DAMAGE_REPORT
  has_usable_tpm ||
    fail "The home is encrypted, but the TPM 2 could not open a test volume. Turn it on in the firmware and run the" \
      "installer again. Until then cryptsetup open on the ISO opens both partitions with the recovery key."
  if [[ $PHASE == finishing ]]; then
    require_key "$HOME_PARTITION" "$RECOVERY_KEY" "The recovery key"
    if open_with_password "$HOME_MAPPING" "$HOME_PARTITION"; then
      return
    fi
  fi
  enroll_home_keys
  open_with_password "$HOME_MAPPING" "$HOME_PARTITION"
  if [[ $PHASE == finishing ]]; then
    return
  fi
  rm -f "$report"
  if ! mount_source ro "/dev/mapper/$HOME_MAPPING" || ! scrub; then
    echo "The home partition could not be read without errors:" >>"$report"
    journalctl --dmesg --no-pager --grep btrfs --lines 100 >>"$report" || true
  fi
  if ! compare_homes "$SOURCE/$HOME_SUBVOLUME" 2>"$WORK_DIRECTORY/differences"; then
    cat "$WORK_DIRECTORY/differences" >>"$report"
  fi
  release_source
  configure_home
  if [[ -e $TARGET/usr/lib/security/pam_oo7.so ]] && ! grep -q pam_oo7.so "$TARGET/etc/pam.d/passwd"; then
    echo "-password  optional     pam_oo7.so use_authtok" >>"$TARGET/etc/pam.d/passwd"
  fi
  sync --file-system "$TARGET"
  set_phase finishing
}

open_converted_system() {
  local account user_name password_hash
  claim_computer
  if ! open_with_tpm "$SYSTEM_MAPPING" "$SYSTEM_PARTITION" tpm2-device=auto; then
    printf '%s' "$RECOVERY_KEY" | cryptsetup open --key-file=- "$SYSTEM_PARTITION" "$SYSTEM_MAPPING"
    NOTES+=("The TPM did not open the system partition for the installer, as it should be once the partition is
bound to Secure Boot. If the start asks for the recovery key too, the documentation of the installer has the
command that binds the partition again.")
  fi
  SUBVOLUMES=(@:/ @log:/var/log @pkg:/var/cache/pacman/pkg)
  mount_subvolumes "${SUBVOLUMES[@]}"
  user_name=$(sed -n 's|^/dev/mapper/home-\([^ ]*\) /home/\1 .*|\1|p' "$TARGET/etc/fstab")
  [[ -n $user_name ]] || fail "The fstab of the new system names no encrypted home."
  account=$(run_conversion_tool account "$TARGET" "$user_name")
  read -r USER_NAME password_hash <<<"$account"
  check_user_password "$password_hash"
  set_user "$USER_NAME"
  find_kernel_image "$TARGET"
  if [[ -e $TARGET$SECURE_BOOT_ANSWER ]]; then
    SECURE_BOOT=$(<"$TARGET$SECURE_BOOT_ANSWER")
  fi
}

install_new_boot_loader() {
  mount --mkdir -o umask=0077 "$ESP_PARTITION" "$TARGET/efi"
  install_boot_loader
  sync --file-system "$TARGET/efi"
}

remove_old_kernel() {
  local path
  while IFS= read -r -d '' path; do
    if [[ -e $TARGET/boot/${path##*/} ]]; then
      rm "$path"
    fi
  done < <(find "$TARGET/efi" "${KERNEL_FILES[@]}" -print0)
}

require_home_owner() {
  local user_id
  user_id=$(awk -F : -v name="$USER_NAME" '$1 == name { print $3 }' "$TARGET/etc/passwd")
  [[ $(stat --format=%u "$HOME_DIRECTORY") == "$user_id" ]] ||
    fail "/home/$USER_NAME does not hold the home of $USER_NAME."
}

copy_old_protection() {
  local entry
  release_source
  mount_source ro "/dev/mapper/$HOME_MAPPING" || return
  for entry in @: @log:/var/log @pkg:/var/cache/pacman/pkg; do
    if [[ -e $SOURCE/${entry%%:*} ]]; then
      run_conversion_tool copy-protection "$SOURCE/${entry%%:*}" "$TARGET${entry#*:}" || return
    fi
  done
  umount "$SOURCE"
}

remove_old_subvolumes() {
  local subvolume device_id
  mount_source noatime "/dev/mapper/$HOME_MAPPING"
  btrfs subvolume set-default 5 "$SOURCE"
  rm -f "$SOURCE/$STRANDED_MARKER"
  for subvolume in @ @log @pkg @home; do
    if [[ -e $SOURCE/$subvolume ]]; then
      btrfs subvolume delete --recursive --commit-after "$SOURCE/$subvolume"
    fi
  done
  device_id=$(read_superblock_field "/dev/mapper/$HOME_MAPPING" dev_item.devid)
  btrfs filesystem resize "$device_id:max" "$SOURCE"
  umount "$SOURCE"
}

remove_old_system() {
  local options
  if [[ -e $TARGET$DAMAGE_REPORT ]]; then
    cat "$TARGET$DAMAGE_REPORT"
  fi
  require_file "$KERNEL_IMAGE"
  if [[ ! -e $TARGET$DAMAGE_REPORT ]]; then
    options=$(findmnt --tab-file "$TARGET/etc/fstab" --noheadings --raw --output OPTIONS "/home/$USER_NAME")
    mount --mkdir -o "$options" "/dev/mapper/$HOME_MAPPING" "$HOME_DIRECTORY"
    require_home_owner
  fi
  (copy_old_protection) || NOTES+=("The attributes +i and +a of protected files could not be copied.")
  if [[ -e $TARGET$DAMAGE_REPORT ]]; then
    NOTES+=("The check of the encrypted home found damage or differences, which /var/log/install-arch.log names.
The old system was not deleted: the subvolumes @, @home, @log and @pkg are still in the home partition.
Compare the files before you delete them.")
  else
    remove_old_subvolumes
  fi
  remove_old_kernel
  sfdisk --no-tell-kernel --part-type "$DISK" "$HOME_NUMBER" "$LUKS_TYPE"
  sfdisk --no-tell-kernel --part-label "$DISK" "$HOME_NUMBER" Home
  sfdisk --no-tell-kernel --part-label "$DISK" "$SYSTEM_NUMBER" System
  rm -rf "$TARGET$STATE_DIRECTORY"
}

print_conversion_outcome() {
  echo "The system is encrypted. Remove the installation medium and restart."
  echo
  echo "The computer starts as far as the login screen without a question. The password of $USER_NAME logs in"
  echo "and opens the encrypted home."
  echo "The recovery key opens the home at the login screen when the TPM cannot, and the system at its start."
  echo "Keep the recovery key somewhere other than this machine."
  echo "Disks that were mounted inside the home are in /mnt, with links at their old places."
}
