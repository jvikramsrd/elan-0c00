#!/bin/sh
# SPDX-License-Identifier: LGPL-2.1-or-later
# Runs simulated_device.py on a libfprint build. Extra words go before python3.
set -eu
build=$(cd "$1" && pwd)
shift
here=$(cd "$(dirname "$0")" && pwd)
export LD_LIBRARY_PATH="$build/libfprint" GI_TYPELIB_PATH="$build/libfprint"
export FP_DRIVERS_ALLOWLIST=elanmoc2 G_DEBUG=fatal-criticals
exec umockdev-wrapper "$@" python3 "$here/simulated_device.py"
