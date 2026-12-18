#!/usr/bin/env bash
set -euo pipefail

export PROSCENIO_URL=${PROSCENIO_URL:-https://github.com/The1fEst/proscenio.git}
export PROSCENIO_BRANCH=${PROSCENIO_BRANCH:-main}
OPTIONS=" $* "
INSTALLER=$(dirname "$(readlink -f "${BASH_SOURCE[0]}")")

fail() {
  echo "$*" >&2
  exit 1
}

install_git() {
  [[ $OPTIONS != *" --dry-run "* && -d /run/archiso ]] || fail "git is needed to read $PROSCENIO_URL."
  systemctl start pacman-init.service &&
    pacman -Sy --needed --noconfirm git
}

download_installer() {
  local directory
  directory=$(mktemp -d) || return
  trap "rm -r '$directory'" EXIT
  if [[ $PROSCENIO_URL == https://github.com/* ]]; then
    curl -fsSL "${PROSCENIO_URL%.git}/archive/$PROSCENIO_BRANCH.tar.gz" |
      tar -xz -C "$directory" --strip-components=1 --wildcards '*/installer' '*/packaging' || return
  else
    command -v git >/dev/null || install_git || return
    git clone --quiet --depth 1 --branch "$PROSCENIO_BRANCH" "$PROSCENIO_URL" "$directory/repository" &&
      mv "$directory/repository/installer" "$directory/repository/packaging" "$directory/" || return
  fi
  INSTALLER=$directory/installer
}

if [[ ! -e $INSTALLER/installation.sh ]]; then
  download_installer || fail "The installer could not be read from branch $PROSCENIO_BRANCH of $PROSCENIO_URL."
fi

if [[ $OPTIONS == *" --help "* || $OPTIONS == *" --answers "* ]]; then
  bash "$INSTALLER/installation.sh" "$@"
else
  python3 -c 'import textual' 2>/dev/null ||
    fail "The menu needs python-textual, which the Arch Linux ISO has. --answers works without it."
  python3 -B "$INSTALLER/menu.py" "$@"
fi
