#!/bin/sh
# SPDX-License-Identifier: LGPL-2.1-or-later
# Builds the libfprint that fprintd uses to talk to the kernel driver, as
# build/libfprint-2.so.2.0.0. Run it as yourself, not with sudo.
#
# Requires: git, meson, ninja, and libfprint's build dependencies (glib, gusb, nss/openssl, etc.).
#   libfprint/build.sh
set -eu
here=$(cd "$(dirname "$0")" && pwd)
build=$here/../build
version=1.94.100
# What the tag must point to, so that nobody can slip in other code.
commit=80a4b5ec612892c5c056c48dddaa561452cf37ec

rm -rf "$build/libfprint" "$build/work"
mkdir -p "$build"
git -c advice.detachedHead=false clone -q --branch "v$version" --depth 1 \
  https://gitlab.freedesktop.org/libfprint/libfprint.git "$build/libfprint"
found=$(git -C "$build/libfprint" rev-parse HEAD)
[ "$found" = "$commit" ] || {
  echo "libfprint v$version is $found, not $commit as expected" >&2
  exit 1
}
git -C "$build/libfprint" apply "$here/libfprint-$version.patch"
meson setup "$build/work" "$build/libfprint" --buildtype=release \
  -Ddoc=false -Dgtk-examples=false -Dudev_rules=disabled -Dudev_hwdb=disabled >"$build/meson.log" ||
  { tail -20 "$build/meson.log" >&2; exit 1; }
ninja -C "$build/work" libfprint/libfprint-2.so.2.0.0 >"$build/ninja.log" ||
  { tail -20 "$build/ninja.log" >&2; exit 1; }
install -m 755 "$build/work/libfprint/libfprint-2.so.2.0.0" "$build/"
echo "built build/libfprint-2.so.2.0.0"
