has_repository_branch() {
  [[ $1 == http* ]] || return 0
  curl -fsSL --max-time 20 "$1/info/refs?service=git-upload-pack" | tr '\0' '\n' |
    grep -ao 'refs/heads/.*' | grep -xF "refs/heads/$2" >/dev/null
}

is_clock_close_to_server() {
  local server_date clock_offset
  server_date=$(curl -fsSI --max-time 20 "$NETWORK_CHECK_URL" | tr -d '\r' | sed -n 's/^[Dd]ate: //p') || return
  clock_offset=$(($(date +%s) - $(date -d "${server_date:-1970-01-01}" +%s)))
  ((clock_offset > -300 && clock_offset < 300))
}

check_machine() {
  ((EUID == 0)) || fail "Run this as root."
  [[ -d /run/archiso ]] || fail "Run this from the Arch Linux ISO, it does not touch an installed system."
  [[ -d $EFI_VARIABLES && $(</sys/firmware/efi/fw_platform_size) == 64 ]] ||
    fail "Start the ISO in 64-bit UEFI mode, this machine started it another way."
  if [[ -e $PID_FILE ]] && kill -0 "$(<"$PID_FILE")" 2>/dev/null; then
    fail "An installation is running already. To watch it: tail -f $LOG"
  fi
  if mountpoint -q "$TARGET" || [[ -e /dev/mapper/$SYSTEM_MAPPING ]]; then
    fail "$TARGET or /dev/mapper/$SYSTEM_MAPPING is in use. Unmount and close it, or restart the ISO."
  fi
}

check_network() {
  local attempt
  curl -fsS --noproxy '*' --max-time 20 -o /dev/null "$NETWORK_CHECK_URL" ||
    fail "There is no network, or only one behind a proxy. For Wi-Fi run: iwctl station wlan0 connect <network>"
  for attempt in {1..60}; do
    if [[ $(timedatectl show --property=NTPSynchronized --value) == yes ]]; then
      break
    fi
    sleep 1
  done
  is_clock_close_to_server ||
    fail "The clock is wrong after $attempt seconds of waiting for it to synchronize. Set it in UTC with:" \
      "timedatectl set-ntp false && timedatectl set-time 'YYYY-MM-DD HH:MM:SS'"
  has_repository_branch "$PROSCENIO_URL" "$PROSCENIO_BRANCH" ||
    fail "No branch $PROSCENIO_BRANCH could be read from $PROSCENIO_URL."
  if [[ $DOTFILES == hypr-dots ]]; then
    has_repository_branch "$HYPR_DOTS_URL" "$HYPR_DOTS_BRANCH" ||
      fail "No branch $HYPR_DOTS_BRANCH could be read from $HYPR_DOTS_URL."
  fi
}

has_usable_tpm() {
  local image device
  local mapping=install-arch-probe-$$
  local status=1
  [[ -e /dev/tpmrm0 ]] || return
  image=$(mktemp /run/install-arch-probe.XXXXXX) || return
  if ! truncate --size 32M "$image" || ! device=$(losetup --find --show "$image"); then
    rm "$image"
    return 1
  fi
  if printf probe | cryptsetup luksFormat --batch-mode --type luks2 --pbkdf pbkdf2 \
    --pbkdf-force-iterations 1000 --key-file=- "$device" &&
    PASSWORD=probe systemd-cryptenroll "${TPM_OPTIONS[@]}" "$device" &&
    systemd-cryptsetup attach "$mapping" "$device" - luks,tpm2-device=auto,headless=true; then
    status=0
    systemd-cryptsetup detach "$mapping"
  fi
  losetup --detach "$device"
  rm "$image"
  return "$status"
}

read_disk_bytes() {
  echo $(($(<"/sys/class/block/${1##*/}/size") * 512))
}

read_sector_size() {
  cat "/sys/class/block/${1##*/}/queue/logical_block_size"
}

is_disk_in_use() {
  lsblk -nro MOUNTPOINTS "$1" | grep . >/dev/null ||
    lsblk -nro FSTYPE "$1" | grep -x iso9660 >/dev/null ||
    lsblk -nro TYPE "$1" | grep -vxE 'disk|part' >/dev/null
}

find_disks() {
  local name type is_read_only
  while read -r name type is_read_only; do
    if [[ $type != disk || $is_read_only != 0 || $name =~ ^(zram|ram|fd) ]]; then
      continue
    fi
    if (($(read_disk_bytes "$name") < (MIN_SYSTEM_GIB + ESP_GIB) * GIB)) ||
      is_disk_in_use "/dev/$name"; then
      continue
    fi
    echo "$name"
  done < <(lsblk -dnro NAME,TYPE,RO)
}

read_partition_table() {
  sfdisk --dump "$1" 2>/dev/null
}

find_largest_gap() {
  awk -v mib="$MIB" '
    /^first-lba:/ { candidates[0] = $2 }
    /^last-lba:/ { disk_end = $2 + 1 }
    /^sector-size:/ { alignment = mib / $2 }
    / : start=/ {
      count++
      match($0, / : start= *[0-9]+, size= *[0-9]+/)
      split(substr($0, RSTART, RLENGTH), fields, /[=,]/)
      starts[count] = fields[2] + 0
      candidates[count] = fields[2] + fields[4]
    }
    END {
      for (i = 0; i <= count; i++) {
        gap_start = int((candidates[i] + alignment - 1) / alignment) * alignment
        gap_end = disk_end
        for (j = 1; j <= count; j++) {
          if (starts[j] >= candidates[i] && starts[j] < gap_end) gap_end = starts[j]
          if (starts[j] < candidates[i] && candidates[j] > candidates[i]) gap_end = 0
        }
        gap_size = int(gap_end / alignment) * alignment - gap_start
        if (gap_size > largest_size) {
          largest_size = gap_size
          largest_start = gap_start
        }
      }
      print largest_start + 0, largest_size + 0
    }
  '
}

measure_free_space() {
  local table sector_size
  table=$(read_partition_table "$1") || true
  if [[ $table != "label: gpt"* || $table != *" : start="* ]]; then
    echo "0 0"
    return
  fi
  sector_size=$(read_sector_size "$1")
  find_largest_gap <<<"$table" | awk -v size="$sector_size" '{ print $1, $2 * size }'
}

has_only_new_partitions() {
  local original_table=$1
  local new_table=$2
  local new_lines uuid
  [[ -z $(comm -23 <(sort <<<"$original_table") <(sort <<<"$new_table")) ]] || return
  new_lines=$(comm -13 <(sort <<<"$original_table") <(sort <<<"$new_table"))
  [[ $(wc -l <<<"$new_lines") == "${#NEW_PARTITION_UUIDS[@]}" ]] || return
  for uuid in "${NEW_PARTITION_UUIDS[@]}"; do
    grep -i "uuid=$uuid," <<<"$new_lines" >/dev/null || return
  done
}

detect_video_drivers() {
  local class id vendor
  local -A drivers=()
  while read -r _ class id _; do
    [[ $class == 03* ]] || continue
    vendor=${id%:*}
    case $vendor in
      1002) drivers[amd]=1 ;;
      8086) drivers[intel]=1 ;;
      10de)
        # nvidia-open drives Turing and newer, whose device IDs start at 1e00.
        if ((16#${id#*:} >= 16#1e00)); then
          drivers[nvidia]=1
        else
          drivers[nouveau]=1
        fi
        ;;
    esac
  done
  if [[ -n ${drivers[nvidia]:-} ]]; then
    unset 'drivers[nouveau]'
  fi
  if ((${#drivers[@]})); then
    echo "${!drivers[@]}"
  else
    echo virtual
  fi
}

list_wanted_firmware() {
  lsmod | awk 'NR > 1 { print $1 }' | xargs modinfo -F firmware || true
}

find_firmware_packages() {
  sed -nE '
    s,^(mrvl|mwl8k|libertas|mwlwifi)/.*,linux-firmware-marvell,p
    s,^mellanox/.*,linux-firmware-mellanox,p
    s,^netronome/.*,linux-firmware-nfp,p
    s,^liquidio/.*,linux-firmware-liquidio,p
    s,^(qed/|qlogic/|ql2|cbfw-|ctfw-|ct2fw-).*,linux-firmware-qlogic,p
  ' | sort -u
}

is_in_setup_mode() {
  local variable=$EFI_VARIABLES/SetupMode-8be4df61-93ca-11d2-aa0d-00e098032b8c
  [[ -r $variable && $(od -An -j4 -N1 -tu1 "$variable") -eq 1 ]]
}

describe_computer() {
  local name free_bytes
  if has_usable_tpm >&2; then
    printf 'tpm\tyes\n'
  else
    printf 'tpm\tno\n'
  fi
  if is_in_setup_mode; then
    printf 'setup_mode\tyes\n'
  else
    printf 'setup_mode\tno\n'
  fi
  printf 'account_names\t%s\n' "$(list_account_names | xargs)"
  printf 'video_drivers\t%s\n' "$(lspci -n | detect_video_drivers)"
  while read -r name; do
    read -r _ free_bytes < <(measure_free_space "/dev/$name")
    printf 'disk\t%s\t%s\n' "$name" "$free_bytes"
    describe_installed_system "$name"
  done < <(find_disks)
}
