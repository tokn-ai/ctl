# Run in the background with no terminal streams. Pin the original proc
# directory so a recycled PID cannot redirect later observations.
trap '' INT QUIT TSTP
cd -P "/proc/$1" || exit
report=$(wslpath -u "$2") || exit
previous=
while [ -L cwd ] && [ -f "$report" ]; do
  # A sentinel preserves trailing newlines for validation in the daemon.
  current=$(readlink -n cwd && printf .) || current=.
  if [ "$current" != "$previous" ]; then
    printf '%s\0%s\0' "$HOME" "${current%.}" > "$report" || exit
    previous=$current
  fi
  sleep 0.5 || exit
done
