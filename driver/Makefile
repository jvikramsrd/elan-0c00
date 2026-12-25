# SPDX-License-Identifier: LGPL-2.1-or-later
# Builds the module outside the kernel tree, for the running kernel by default.
KERNEL ?= $(shell uname -r)
KDIR ?= /lib/modules/$(KERNEL)/build
# The kernel only accepts the very compiler it was built with, which is the
# distribution's, not one from rustup.
RUSTC ?= /usr/bin/rustc

obj-m := elanfp.o

all:
	$(MAKE) -C $(KDIR) M=$(CURDIR) RUSTC=$(RUSTC) modules

clean:
	$(MAKE) -C $(KDIR) M=$(CURDIR) RUSTC=$(RUSTC) clean

.PHONY: all clean
