CACHYOS_KEY=882DCFE48E2051D48E2562ABF3B607488DB35A47
CACHYOS_KEY_SERVER=hkps://keyserver.ubuntu.com
CACHYOS_SERVERS=(https://cdn77.cachyos.org/repo https://mirror.cachyos.org/repo)
CACHYOS_PACKAGES=(cachyos-keyring cachyos-mirrorlist cachyos-v3-mirrorlist cachyos-v4-mirrorlist)
CACHYOS_DIRECTORY=/run/install-arch/cachyos
CACHYOS_PACMAN_CONFIG=$CACHYOS_DIRECTORY/pacman.conf

is_cachyos_kernel() {
  [[ $KERNEL == linux-cachyos* ]]
}

detect_cpu_level() {
  # The packages for znver4 use AVX512-BF16, which a virtual machine can hide from its guest.
  awk '
    / x86-64-v3 \(supported/ { level = "v3" }
    / x86-64-v4 \(supported/ { has_v4 = 1 }
    /^vendor_id.*AuthenticAMD/ { is_amd = 1 }
    /^flags.* avx512_bf16( |$)/ { has_bf16 = 1 }
    END {
      if (has_v4) level = is_amd && has_bf16 ? "znver4" : "v4"
      print level
    }
  '
}

find_cpu_level() {
  { /lib/ld-linux-x86-64.so.2 --help && cat /proc/cpuinfo; } | detect_cpu_level
}

add_cachyos_repositories() {
  local file=$1
  local level=$2
  local repository mirror_list edited_text
  local architectures=x86_64
  local entries=
  case $level in
    v3) architectures+=" x86_64_v3" ;;
    v4 | znver4) architectures+=" x86_64_v3 x86_64_v4" ;;
  esac
  for repository in ${level:+cachyos-$level cachyos-core-$level cachyos-extra-$level} cachyos; do
    mirror_list=cachyos-${architectures##*_}-mirrorlist
    if [[ $repository == cachyos ]]; then
      mirror_list=cachyos-mirrorlist
    fi
    entries+="[$repository]\nSigLevel = Required DatabaseOptional\nInclude = /etc/pacman.d/$mirror_list\n\n"
  done
  edited_text=$(awk -v architectures="$architectures" -v entries="$entries" '
    /^Architecture *=/ { print "Architecture = " architectures; has_architectures = 1; next }
    /^\[/ && $0 != "[options]" && !has_entries { printf "%s", entries; has_entries = 1 }
    { print }
    END { exit !(has_architectures && has_entries) }
  ' "$file") || fail "$file does not have the lines to put the CachyOS repositories next to."
  echo "$edited_text" >"$file"
}

write_cachyos_mirror_lists() {
  local suffix
  for suffix in "" _v3 _v4; do
    printf "Server = %s/\$arch$suffix/\$repo\n" "${CACHYOS_SERVERS[@]}" \
      >"$1/cachyos${suffix/_/-}-mirrorlist"
  done
}

trust_cachyos_key() {
  local attempt
  systemctl start pacman-init.service || true
  for attempt in {1..3}; do
    if timeout 60 pacman-key --keyserver "$CACHYOS_KEY_SERVER" --recv-keys "$CACHYOS_KEY"; then
      pacman-key --lsign-key "$CACHYOS_KEY" ||
        fail "The signing key of CachyOS could not be trusted. Nothing was changed. Choose another kernel."
      return
    fi
  done
  fail "The signing key of CachyOS could not be read from $CACHYOS_KEY_SERVER in $attempt attempts." \
    "Nothing was changed. Try again or choose another kernel."
}

check_cachyos_packages() {
  local names packages
  local options=(--config "$CACHYOS_PACMAN_CONFIG" --dbpath "$CACHYOS_DIRECTORY/database")
  trust_cachyos_key
  rm -rf "$CACHYOS_DIRECTORY"
  mkdir -p "$CACHYOS_DIRECTORY/database"
  cp /etc/pacman.conf "$CACHYOS_PACMAN_CONFIG"
  add_cachyos_repositories "$CACHYOS_PACMAN_CONFIG" "$(find_cpu_level)"
  write_cachyos_mirror_lists /etc/pacman.d
  pacman "${options[@]}" -Sy ||
    fail "The repositories of CachyOS could not be read. Nothing was changed. Try again or choose another kernel."
  names=$(list_packages)
  mapfile -t packages <<<"$names"
  pacman "${options[@]}" -S --print --noconfirm "${packages[@]}" >/dev/null ||
    fail "The packages of CachyOS and Arch Linux do not fit together at the moment. Nothing was changed." \
      "Try again later or choose another kernel."
}
