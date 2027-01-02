#!/bin/sh
# Executed on a POSIX host, with one OpenSSH public key on stdin.
set -eu
umask 077
IFS=' ' read -r algorithm blob comment
[ "$algorithm" = ecdsa-sha2-nistp256 ] && [ "$comment" = ctl-mobile ] || exit 1
case "$blob" in ''|*[!A-Za-z0-9+/=]*) exit 1 ;; esac
cd "${HOME:?}"
[ ! -L .ssh ]
mkdir -p .ssh
cd ./.ssh
mkdir .ctl-mobile-install
trap 'rmdir .ctl-mobile-install' EXIT
[ ! -L authorized_keys ]
if [ ! -e authorized_keys ]; then
  (set -C; : > authorized_keys)
fi
[ -f authorized_keys ]
# Match the key even when it has options or a different comment. Never
# bypass restrictions by adding the same key again without its options.
present=$(awk -v key="$blob" '
  /^[[:space:]]*#/ { next }
  { sub(/\r$/, ""); for (i = 2; i <= NF; i++) if ($i == key) { print "yes"; exit } }
' authorized_keys)
if [ -z "$present" ]; then
  if [ -s authorized_keys ] && [ -n "$(tail -c 1 authorized_keys)" ]; then
    printf '\n' >> authorized_keys
  fi
  printf '%s %s %s\n' "$algorithm" "$blob" "$comment" >> authorized_keys
fi
