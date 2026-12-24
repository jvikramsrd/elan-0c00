#!/bin/sh
# SPDX-License-Identifier: LGPL-2.1-or-later
# Builds Fedora's libfprint package with the elanmoc2 driver added.
# Run on Fedora (or in a fedora container) with rpm-build and cargo installed.
#
#   dnf download --source libfprint && sudo dnf builddep libfprint-*.src.rpm
#   packaging/build-rpm.sh libfprint-*.src.rpm OUTPUT_DIR
set -eu

[ $# -eq 2 ] || { echo "usage: $0 LIBFPRINT_SRC_RPM OUTPUT_DIR" >&2; exit 2; }
here=$(cd "$(dirname "$0")/.." && pwd)
srpm=$(realpath "$1")
mkdir -p "$2"
out=$(cd "$2" && pwd)
top=$(mktemp -d)
trap 'rm -rf "$top"' EXIT

rpm --define "_topdir $top" -i "$srpm" 2>/dev/null
spec=$top/SPECS/libfprint.spec
mkdir "$top/SOURCES/elanmoc2"
cp -r "$here/Cargo.toml" "$here/Cargo.lock" "$here/crates" "$here/libfprint" "$top/SOURCES/elanmoc2/"

# The extra release suffix sorts after Fedora's build of the same release and
# before Fedora's next one.
sed -i \
  -e 's/^Release:.*/&.elanmoc2.1/' \
  -e 's/^BuildRequires:  meson$/&\nBuildRequires:  cargo/' \
  -e "s|^%autosetup.*|&\n%{_sourcedir}/elanmoc2/libfprint/integrate.sh .|" "$spec"
grep -q integrate.sh "$spec" && grep -q 'elanmoc2\.1$' "$spec" || {
  echo "the spec file has an unexpected layout" >&2
  exit 1
}
rpmbuild --define "_topdir $top" -ba "$spec"
cp "$top"/RPMS/*/*.rpm "$top"/SRPMS/*.rpm "$out/"
