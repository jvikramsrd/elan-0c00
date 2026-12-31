# SPDX-License-Identifier: LGPL-2.1-or-later
# Top-level Makefile for the elanfp Linux kernel driver and optional integrations.

CC ?= cc
LIBFPRINT_SO ?= $(CURDIR)/build/libfprint-2.so.2.0.0

DRIVER_TARGETS := all modules sign modules_install install-headers install clean rust-analyzer rustfmt rustfmtcheck

.PHONY: $(DRIVER_TARGETS) uninstall load unload test check-uapi \
	install-selinux uninstall-selinux \
	install-fprintd uninstall-fprintd \
	install-system uninstall-system help

$(DRIVER_TARGETS):
	$(MAKE) -C driver $@

uninstall:
	-rmmod elanfp 2>/dev/null || true
	$(MAKE) -C driver uninstall

load:
	modprobe elanfp
	@udevadm settle 2>/dev/null || true
	@if [ -e /dev/elanfp ] && selinuxenabled 2>/dev/null && command -v restorecon >/dev/null 2>&1; then \
		restorecon -F /dev/elanfp; \
	fi

unload:
	rmmod elanfp

test:
	cargo test --manifest-path tests/protocol/Cargo.toml

check-uapi:
	printf '%s\n' \
		'#include "elanfp.h"' \
		'typedef char assert_info_size[(sizeof(struct elanfp_info) == 16) ? 1 : -1];' \
		'typedef char assert_start_size[(sizeof(struct elanfp_start) == 12 + ELANFP_MAX_ID) ? 1 : -1];' \
		'typedef char assert_event_size[(sizeof(struct elanfp_event) == 12 + ELANFP_MAX_ID) ? 1 : -1];' \
		| $(CC) -I driver -Wall -Wextra -Werror -std=gnu90 -fsyntax-only -x c -

install-selinux:
	@if ! selinuxenabled 2>/dev/null; then \
		echo "SELinux is not enabled; skipping policy install."; \
		exit 0; \
	fi; \
	command -v semodule >/dev/null 2>&1 || { echo "error: semodule not found." >&2; exit 1; }; \
	semodule -i system/elanfp.cil; \
	if [ -e /dev/elanfp ] && command -v restorecon >/dev/null 2>&1; then \
		restorecon -F /dev/elanfp; \
	fi

uninstall-selinux:
	@if command -v semodule >/dev/null 2>&1 && semodule -l 2>/dev/null | grep -Eq '^elanfp([[:space:]]|$$)'; then \
		semodule -r elanfp; \
	fi
	@if [ -e /dev/elanfp ] && selinuxenabled 2>/dev/null && command -v restorecon >/dev/null 2>&1; then \
		restorecon -F /dev/elanfp; \
	fi

install-fprintd:
	$(CURDIR)/install.sh --fprintd-only "$(LIBFPRINT_SO)"

uninstall-fprintd:
	$(CURDIR)/uninstall.sh --fprintd-only

install-system: install-selinux
	@if [ -f "$(LIBFPRINT_SO)" ]; then \
		$(MAKE) install-fprintd LIBFPRINT_SO="$(LIBFPRINT_SO)"; \
	fi
	$(MAKE) install
	$(MAKE) load

uninstall-system:
	$(CURDIR)/uninstall.sh

help:
	@printf '%s\n' \
		'Kernel driver targets:' \
		'  all / modules       Build elanfp.ko via Kbuild' \
		'  sign                Sign elanfp.ko via scripts/sign-file' \
		'  modules_install     Install elanfp.ko and run depmod' \
		'  install-headers     Install elanfp.h UAPI header' \
		'  install             Build, optionally sign, install module and header' \
		'  uninstall           Unload (if loaded) and remove module and header' \
		'  load / unload       Load (modprobe) or unload (rmmod) elanfp' \
		'  clean               Clean Kbuild artifacts' \
		'  test                Run userspace protocol unit tests' \
		'  check-uapi          Compile-check driver/elanfp.h in strict C90' \
		'  rust-analyzer       Generate driver/rust-project.json via Kbuild' \
		'  rustfmt             Format Rust driver sources' \
		'  rustfmtcheck        Verify Rust driver formatting' \
		'' \
		'Optional security and userspace targets:' \
		'  install-selinux     Load system/elanfp.cil if SELinux is enabled' \
		'  uninstall-selinux   Remove the elanfp SELinux policy module' \
		'  install-fprintd     Install optional libfprint override and drop-in' \
		'  uninstall-fprintd   Remove optional libfprint override and drop-in' \
		'  install-system      SELinux -> optional fprintd -> install -> load' \
		'  uninstall-system    Remove driver, optional fprintd, and SELinux policy' \
		'' \
		'Key variables:' \
		'  KDIR, KERNEL, LLVM, RUSTC, INSTALL_MOD_PATH, INSTALL_MOD_DIR,' \
		'  PREFIX, DESTDIR, SIGN_KEY, SIGN_CERT, SIGN_HASH, LIBFPRINT_SO, CC'
