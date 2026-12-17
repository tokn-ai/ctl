#!/bin/sh
# Called by the two TUN providers with a minimal build context.
set -eu

if command -v docker >/dev/null 2>&1; then
  engine=docker
elif command -v podman >/dev/null 2>&1; then
  engine=podman
else
  printf '%s\n' 'Install Docker or Podman on the machine where the VPN will run, then retry the build.' >&2
  exit 1
fi

# Podman can also be installed as docker. Its default OCI format drops the
# Dockerfile health check, which the VPN runtime needs.
if [ "$engine" = podman ] || "$engine" build --help | grep -q BUILDAH_FORMAT; then
  set -- --format=docker "$@"
fi
exec "$engine" build "$@"
