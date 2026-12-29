# Run inside the distribution so even 127.0.0.1 refers to the Linux service.
# No arguments means a capability check, without contacting the destination.
set -eu
if command -v nc >/dev/null 2>&1; then
  case "$(nc -h 2>&1)" in
    *-N*)
      printf 'ctl-wsl-tcp-v1\n'
      [ "$#" -ne 0 ] || exit 0
      # OpenBSD netcat propagates a client half-close to the TCP socket.
      exec nc -N -- "$1" "$2"
      ;;
  esac
fi

if ! command -v bash >/dev/null 2>&1 || ! command -v cat >/dev/null 2>&1; then
  echo 'WSL TCP forwarding needs OpenBSD netcat or Bash with cat in the default distribution.' >&2
  exit 127
fi
printf 'ctl-wsl-raw-v1\n'
[ "$#" -ne 0 ] || exit 0
# Keep the download in the supervised process. Closing its stdin pipe
# releases the background upload worker when the listener is cancelled.
exec bash --noprofile --norc -c '
  exec 3<>"/dev/tcp/$1/$2" 4<&0 || exit 1
  cat <&4 >&3 &
  exec cat <&3
' ctl-wsl "$1" "$2"
