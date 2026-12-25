// SPDX-License-Identifier: GPL-2.0
/*
 * For the tests only: makes the simulated reader, or something that it hangs
 * on, look like it is plugged in from outside. On a real computer the firmware
 * says so.
 */
#include <linux/module.h>
#include <linux/usb.h>

static int level;
module_param(level, int, 0);
MODULE_PARM_DESC(level, "0: the reader, 1: its hub, 2: the USB controller");

static struct device *marked;
static enum device_removable before;

static int find(struct usb_device *udev, void *unused)
{
	struct device *dev = &udev->dev;
	int i;

	if (le16_to_cpu(udev->descriptor.idVendor) != 0x04f3)
		return 0;
	for (i = 0; i < level && dev; i++)
		dev = dev->parent;
	marked = get_device(dev);
	return 1;
}

static int __init mark_init(void)
{
	usb_for_each_dev(NULL, find);
	if (!marked)
		return -ENODEV;
	before = marked->removable;
	dev_set_removable(marked, DEVICE_REMOVABLE);
	return 0;
}

static void __exit mark_exit(void)
{
	dev_set_removable(marked, before);
	put_device(marked);
}

module_init(mark_init);
module_exit(mark_exit);
MODULE_LICENSE("GPL");
MODULE_DESCRIPTION("Marks the simulated fingerprint reader as external");
