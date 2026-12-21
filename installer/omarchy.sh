OMARCHY_KEYS=(40DFB630FF42BCFFB047046CF0134EE680CAC571 0C370F6E842C95CE724A651F8421F6BC798B6132)
OMARCHY_KEY_ADDRESS=pkgs@omarchy.org
OMARCHY_SERVER='https://pkgs.omarchy.org/stable/$arch'
OMARCHY_MIRROR_SERVER='https://stable-mirror.omarchy.org/$repo/os/$arch'
OMARCHY_PACKAGES=(omarchy-keyring)
OMARCHY_DIRECTORY=/run/install-arch/omarchy
OMARCHY_PACMAN_CONFIG=$OMARCHY_DIRECTORY/pacman.conf

is_omarchy_kernel() {
  [[ $KERNEL == linux-omarchy* ]]
}

add_omarchy_repository() {
  local file=$1
  local edited_text
  edited_text=$(awk -v entry="[omarchy]\nSigLevel = Required DatabaseOptional\nServer = $OMARCHY_SERVER\n\n" '
    /^\[/ && $0 != "[options]" && !has_entry { printf "%s", entry; has_entry = 1 }
    { print }
    END { exit !has_entry }
  ' "$file") || fail "$file does not have the lines to put the Omarchy repository next to."
  echo "$edited_text" >"$file"
}

write_omarchy_mirror_list() {
  printf 'Server = %s\n' "$OMARCHY_MIRROR_SERVER" >"$1"
}

check_omarchy_packages() {
  trust_signing_keys Omarchy "the Web Key Directory of $OMARCHY_KEY_ADDRESS" "${OMARCHY_KEYS[@]}" -- \
    --recv-keys "$OMARCHY_KEY_ADDRESS"
  rm -rf "$OMARCHY_DIRECTORY"
  mkdir -p "$OMARCHY_DIRECTORY/database"
  write_omarchy_mirror_list "$OMARCHY_DIRECTORY/mirrorlist"
  awk -v arch_include="Include = $MIRROR_LIST" -v snapshot_include="Include = $OMARCHY_DIRECTORY/mirrorlist" '
    $0 == arch_include { $0 = snapshot_include; has_include = 1 }
    { print }
    END { exit !has_include }
  ' /etc/pacman.conf >"$OMARCHY_PACMAN_CONFIG" || fail "/etc/pacman.conf does not include $MIRROR_LIST."
  add_omarchy_repository "$OMARCHY_PACMAN_CONFIG"
  check_repository_packages Omarchy "$OMARCHY_PACMAN_CONFIG" "$OMARCHY_DIRECTORY/database"
}
