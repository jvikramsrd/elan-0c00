#!/bin/sh
# SPDX-License-Identifier: LGPL-2.1-or-later
# Adds the elanmoc2 driver to a libfprint source tree (tested on 1.94.100).
set -eu

[ $# -eq 1 ] && [ -f "$1/libfprint/fpi-device.h" ] || {
  echo "usage: $0 LIBFPRINT_SOURCE_DIR" >&2
  exit 2
}
here=$(cd "$(dirname "$0")/.." && pwd)
tree=$(cd "$1" && pwd)
driver=$tree/libfprint/drivers/elanmoc2

[ ! -e "$driver" ] || {
  echo "$driver already exists" >&2
  exit 1
}
(cd "$tree" && git apply -p1 "$here/libfprint/meson.patch")
# Inside an unrelated repository git skips the files without an error.
grep -q "elanmoc2-core" "$tree/meson.build" || {
  echo "the build files were not patched" >&2
  exit 1
}

mkdir -p "$driver/rust/crates"
cp "$here/libfprint/elanmoc2.c" "$here/crates/ffi/include/elanmoc2-core.h" "$driver/"
cp "$here/Cargo.toml" "$here/Cargo.lock" "$driver/rust/"
for crate in core ffi cli; do
  mkdir -p "$driver/rust/crates/$crate"
  cp -r "$here/crates/$crate/Cargo.toml" "$here/crates/$crate/src" "$driver/rust/crates/$crate/"
done
echo "elanmoc2 added to $tree"
