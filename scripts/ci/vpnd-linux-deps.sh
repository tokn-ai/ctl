#!/usr/bin/env bash
# Native Linux release workers also run in WSL. libxml2 has incompatible
# SONAMEs across Ubuntu releases. Build the minimal parser already pinned
# by anyconnect-sys and use private library names so -l cannot select a
# shared library from the runner.
set -euo pipefail

target="${1:?expected a native Linux target}"
[[ "$target" == "$(rustc -vV | sed -n 's/^host: //p')" && "$target" == *-unknown-linux-gnu ]]
manifest=$(cargo metadata --locked --format-version 1 --filter-platform "$target" |
  jq -er '.packages[] | select(.name == "anyconnect-sys") | .manifest_path')
source_dir="$(dirname "$manifest")/vendor/libxml2"
prefix="${CARGO_TARGET_DIR:-$PWD/target}/vpnd-deps/$target"
mkdir -p "$prefix"/{lib,include}
objects=$(mktemp -d "$prefix/objects.XXXXXXXX")
trap 'rm -rf -- "$objects"' EXIT
ln -sfn "$source_dir/include" "$prefix/include/libxml2"
(
  cd "$objects"
  cc -O2 -fPIC -std=c11 -DLIBXML_STATIC -I"$source_dir/config/ohos" \
    -I"$source_dir" -I"$source_dir/include" -c "$source_dir"/*.c
  ar rcs libvpnd_xml2.a ./*.o
  mv libvpnd_xml2.a "$prefix/lib/"
)
for header in zlib.h zconf.h; do
  cp "$(pkg-config --variable=includedir zlib)/$header" "$prefix/include/"
done
cp "$(cc -print-file-name=libz.a)" "$prefix/lib/libvpnd_z.a"
printf 'ANYCONNECT_LIBXML2_DIR=%s\nANYCONNECT_LIBXML2_LIBS=vpnd_xml2\n' "$prefix"
printf 'ANYCONNECT_ZLIB_DIR=%s\nANYCONNECT_ZLIB_LIBS=vpnd_z\n' "$prefix"
