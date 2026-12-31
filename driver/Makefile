# SPDX-License-Identifier: LGPL-2.1-or-later
# External kernel module Makefile following Documentation/kbuild/modules.rst.
# The module target itself is declared in Kbuild.

KERNEL ?= $(shell uname -r)
KDIR ?= /lib/modules/$(KERNEL)/build
KRELEASE := $(or $(strip $(shell cat $(KDIR)/include/config/kernel.release 2>/dev/null)),$(KERNEL))
INSTALL_MOD_PATH ?=
INSTALL_MOD_DIR ?= updates
PREFIX ?= /usr/local
DESTDIR ?=
RUSTC ?= $(if $(wildcard /usr/bin/rustc),/usr/bin/rustc,rustc)
SIGN_KEY ?=
SIGN_CERT ?=
SIGN_HASH ?= sha256

ifeq ($(origin LLVM),undefined)
  ifneq ($(shell grep -qs '^CONFIG_CC_IS_CLANG=y$$' $(KDIR)/.config $(KDIR)/include/config/auto.conf && echo yes),)
    LLVM := 1
  endif
endif

KBUILD_ARGS := RUSTC=$(RUSTC) $(if $(LLVM),LLVM=$(LLVM))
MOD_INSTALL_ARGS := INSTALL_MOD_DIR=$(INSTALL_MOD_DIR) $(if $(INSTALL_MOD_PATH),INSTALL_MOD_PATH=$(INSTALL_MOD_PATH))
MODROOT := $(INSTALL_MOD_PATH)/lib/modules/$(KRELEASE)
RUST_SOURCES := $(CURDIR)/elanfp.rs $(CURDIR)/code.rs $(CURDIR)/proto.rs $(CURDIR)/session.rs

.PHONY: all check-kdir modules sign modules_install install-headers install uninstall clean rust-analyzer rustfmt rustfmtcheck help

all: modules

check-kdir:
	@if [ ! -d "$(KDIR)" ]; then \
		echo "error: kernel build directory '$(KDIR)' not found." >&2; \
		echo "Set KDIR=/path/to/linux/build or KERNEL=<version>." >&2; \
		exit 1; \
	fi
	@if ! command -v "$(RUSTC)" >/dev/null 2>&1 && [ ! -x "$(RUSTC)" ]; then \
		echo "error: Rust compiler '$(RUSTC)' not found." >&2; \
		echo "Set RUSTC=/path/to/rustc." >&2; \
		exit 1; \
	fi
	@kconfig=""; \
	for candidate in "$(KDIR)/.config" "$(KDIR)/include/config/auto.conf" "/boot/config-$(KRELEASE)"; do \
		if [ -r "$$candidate" ]; then \
			kconfig="$$candidate"; \
			break; \
		fi; \
	done; \
	if [ -n "$$kconfig" ]; then \
		if ! grep -q '^CONFIG_RUST=y$$' "$$kconfig"; then \
			echo "error: kernel config '$$kconfig' does not have CONFIG_RUST=y enabled." >&2; \
			exit 1; \
		fi; \
		if ! grep -q '^CONFIG_USB=y$$' "$$kconfig"; then \
			echo "error: kernel config '$$kconfig' does not have CONFIG_USB=y enabled (required by Rust USB bindings)." >&2; \
			exit 1; \
		fi; \
	fi

modules: check-kdir
	$(MAKE) -C $(KDIR) M=$(CURDIR) $(KBUILD_ARGS) modules

sign:
	@if [ -z "$(SIGN_KEY)" ] || [ -z "$(SIGN_CERT)" ]; then \
		echo "error: SIGN_KEY and SIGN_CERT must both be set to sign elanfp.ko." >&2; \
		echo "Usage: make sign SIGN_KEY=/path/to/priv.pem SIGN_CERT=/path/to/cert.der [SIGN_HASH=sha256]" >&2; \
		exit 1; \
	fi
	@if [ ! -f "$(CURDIR)/elanfp.ko" ]; then \
		echo "error: $(CURDIR)/elanfp.ko not found; run 'make modules' first." >&2; \
		exit 1; \
	fi
	@if [ ! -x "$(KDIR)/scripts/sign-file" ]; then \
		echo "error: $(KDIR)/scripts/sign-file not found or not executable." >&2; \
		exit 1; \
	fi
	$(KDIR)/scripts/sign-file $(SIGN_HASH) "$(SIGN_KEY)" "$(SIGN_CERT)" $(CURDIR)/elanfp.ko

modules_install: check-kdir
	@if [ ! -f "$(CURDIR)/elanfp.ko" ]; then \
		echo "error: $(CURDIR)/elanfp.ko not found; run 'make' first." >&2; \
		exit 1; \
	fi
	$(MAKE) -C $(KDIR) M=$(CURDIR) $(KBUILD_ARGS) $(MOD_INSTALL_ARGS) modules_install
	@if [ -z "$(INSTALL_MOD_PATH)" ] && command -v depmod >/dev/null 2>&1; then \
		depmod -a "$(KRELEASE)"; \
	fi

install-headers:
	install -D -m 644 $(CURDIR)/elanfp.h $(DESTDIR)$(PREFIX)/include/linux/elanfp.h

install: modules
	@if [ -n "$(SIGN_KEY)$(SIGN_CERT)" ]; then \
		if [ -z "$(SIGN_KEY)" ] || [ -z "$(SIGN_CERT)" ]; then \
			echo "error: SIGN_KEY and SIGN_CERT must both be set to sign elanfp.ko." >&2; \
			exit 1; \
		fi; \
		if [ ! -x "$(KDIR)/scripts/sign-file" ]; then \
			echo "error: $(KDIR)/scripts/sign-file not found or not executable." >&2; \
			exit 1; \
		fi; \
		$(KDIR)/scripts/sign-file $(SIGN_HASH) "$(SIGN_KEY)" "$(SIGN_CERT)" $(CURDIR)/elanfp.ko; \
	fi
	$(MAKE) -C $(KDIR) M=$(CURDIR) $(KBUILD_ARGS) $(MOD_INSTALL_ARGS) modules_install
	@if [ -z "$(INSTALL_MOD_PATH)" ] && command -v depmod >/dev/null 2>&1; then \
		depmod -a "$(KRELEASE)"; \
	fi
	install -D -m 644 $(CURDIR)/elanfp.h $(DESTDIR)$(PREFIX)/include/linux/elanfp.h

uninstall:
	rm -f $(MODROOT)/$(INSTALL_MOD_DIR)/elanfp.ko $(MODROOT)/$(INSTALL_MOD_DIR)/elanfp.ko.* \
		$(MODROOT)/extra/elanfp.ko $(MODROOT)/extra/elanfp.ko.*
	rm -f $(DESTDIR)$(PREFIX)/include/linux/elanfp.h
	@if [ -z "$(INSTALL_MOD_PATH)" ] && command -v depmod >/dev/null 2>&1 && [ -d "$(MODROOT)" ]; then \
		depmod -a "$(KRELEASE)"; \
	fi

clean:
	@if [ -d "$(KDIR)" ]; then \
		$(MAKE) -C $(KDIR) M=$(CURDIR) $(KBUILD_ARGS) clean; \
	else \
		rm -rf $(CURDIR)/elanfp.ko $(CURDIR)/elanfp.o $(CURDIR)/elanfp.mod \
			$(CURDIR)/elanfp.mod.c $(CURDIR)/elanfp.mod.o $(CURDIR)/*.rmeta \
			$(CURDIR)/Module.symvers $(CURDIR)/modules.order $(CURDIR)/.*.cmd \
			$(CURDIR)/.tmp_versions; \
	fi

rust-analyzer: check-kdir
	$(MAKE) -C $(KDIR) M=$(CURDIR) $(KBUILD_ARGS) rust-analyzer

rustfmt:
	rustfmt --edition 2021 $(RUST_SOURCES)

rustfmtcheck:
	rustfmt --edition 2021 --check $(RUST_SOURCES)

help:
	@printf '%s\n' \
		'Targets:' \
		'  all / modules     Build elanfp.ko against KDIR' \
		'  sign              Sign elanfp.ko via KDIR/scripts/sign-file' \
		'  modules_install   Install elanfp.ko via Kbuild and run depmod' \
		'  install-headers   Install elanfp.h to DESTDIR/PREFIX/include/linux/' \
		'  install           Build, optionally sign, install module and header' \
		'  uninstall         Remove installed module(s) and header, run depmod' \
		'  clean             Clean Kbuild artifacts' \
		'  rust-analyzer     Generate rust-project.json via Kbuild' \
		'  rustfmt           Format Rust driver sources' \
		'  rustfmtcheck      Verify Rust driver formatting' \
		'' \
		'Variables:' \
		'  KERNEL            Target kernel version (default: uname -r)' \
		'  KDIR              Kernel build tree (default: /lib/modules/$$(KERNEL)/build)' \
		'  LLVM              Set to 1 for Clang kernels (auto-detected if unset)' \
		'  RUSTC             Rust compiler (default: /usr/bin/rustc if present)' \
		'  INSTALL_MOD_PATH  Staging prefix for modules_install / uninstall' \
		'  INSTALL_MOD_DIR   Subdirectory under /lib/modules/$$(KERNEL)/ (default: updates)' \
		'  PREFIX / DESTDIR  Header install prefix (default: /usr/local)' \
		'  SIGN_KEY          Private key for scripts/sign-file (honors KBUILD_SIGN_PIN)' \
		'  SIGN_CERT         X.509 certificate for scripts/sign-file' \
		'  SIGN_HASH         Hash algorithm for scripts/sign-file (default: sha256)'
