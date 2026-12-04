# sh guardian for a single module-pipe-source. All PCM uses the private FIFO.
set -eu
umask 077
dir=$(mktemp -d /tmp/ctream-mic.XXXXXXXXXX)
fifo=$dir/pcm
cleanup() {
  # A restarted server may have reused the numeric module ID. Match our FIFO.
  result=0
  if modules=$(timeout 5 pactl list short modules); then
    owned=$(printf '%s\n' "$modules" | awk -v arg="file=$fifo" '
      $2 == "module-pipe-source" {
        for (i = 3; i <= NF; i++) if ($i == arg) print $1
      }')
    if [ -n "$owned" ]; then
      timeout 5 pactl unload-module "$owned" || result=1
    fi
  else
    result=1
  fi
  rm -f -- "$fifo"
  rmdir -- "$dir"
  return "$result"
}
trap 'code=$?; trap - EXIT; cleanup || exit 1; exit "$code"' EXIT
trap 'exit 1' HUP INT TERM PIPE
timeout 5 pactl load-module module-pipe-source "file=$fifo" "source_name=$1" \
  "source_properties=device.description=$1" format=s16le "rate=$2" "channels=$3" >/dev/null
printf '%s\n' "$fifo"
cat >/dev/null
