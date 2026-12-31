/* SPDX-License-Identifier: LGPL-2.1+ WITH Linux-syscall-note */
/*
 * /dev/elanfp: ELAN match-on-chip fingerprint reader
 *
 * Start an operation, then call ELANFP_IOC_NEXT until it returns
 * ELANFP_EVENT_DONE or ELANFP_EVENT_FAILED, or fails. One program at a time
 * can have the file open; closing it, or crashing, ends the operation.
 *
 * Keep in step with elanfp.rs and code.rs.
 */
#ifndef _UAPI_LINUX_ELANFP_H
#define _UAPI_LINUX_ELANFP_H

#include <linux/ioctl.h>
#include <linux/types.h>

#define ELANFP_ABI_VERSION 1
#define ELANFP_MAX_ID 128

/*
 * elanfp_info.flags: the reader can list its prints and tells where it stores
 * them. If not, they are only known by their ID, and the slot is ignored.
 */
#define ELANFP_FLAG_CAN_LIST (1U << 0)

struct elanfp_info {
	__u32 abi;
	__u16 vendor;
	__u16 product;
	__u32 enroll_stages;
	__u32 flags;
};

enum elanfp_operation {
	ELANFP_OP_IDENTIFY = 0,
	ELANFP_OP_ENROLL = 1,	/* id */
	ELANFP_OP_LIST = 2,
	ELANFP_OP_DELETE = 3,	/* slot, id */
	ELANFP_OP_CLEAR = 4,	/* also removes prints made by other systems */
};

struct elanfp_start {
	__u32 operation;
	__u32 slot;
	__u32 id_len;
	__u8 id[ELANFP_MAX_ID];	/* cut to what the reader can store */
};

enum elanfp_event_kind {
	ELANFP_EVENT_TOUCH = 0,		/* the reader now waits for a finger */
	ELANFP_EVENT_BAD_TOUCH = 1,	/* value: enum elanfp_touch */
	ELANFP_EVENT_STAGE = 2,		/* value: touches done */
	ELANFP_EVENT_MATCH = 3,		/* value: slot; id */
	ELANFP_EVENT_NO_MATCH = 4,
	ELANFP_EVENT_PRINT = 5,		/* value: slot; id */
	ELANFP_EVENT_ENROLLED = 6,	/* value: slot if CAN_LIST; id */
	ELANFP_EVENT_DONE = 7,
	ELANFP_EVENT_FAILED = 8,	/* value: enum elanfp_error */
};

enum elanfp_touch {
	ELANFP_TOUCH_MOVE = 0,
	ELANFP_TOUCH_DIRTY = 1,
	ELANFP_TOUCH_TOO_SMALL = 2,
	ELANFP_TOUCH_MISMATCH = 3,
};

enum elanfp_error {
	ELANFP_ERROR_PROTOCOL = 0,
	ELANFP_ERROR_NO_REPLY = 1,
	ELANFP_ERROR_REFUSED = 2,
	ELANFP_ERROR_DEVICE = 3,
	ELANFP_ERROR_STORAGE_FULL = 4,
	ELANFP_ERROR_DUPLICATE = 5,
	ELANFP_ERROR_NOT_FOUND = 6,
	ELANFP_ERROR_INCOMPLETE_LIST = 7,
	ELANFP_ERROR_NOT_CLEARED = 8,
	ELANFP_ERROR_TOO_MANY_RETRIES = 9,
	ELANFP_ERROR_INTERNAL = 10,
	ELANFP_ERROR_UNSUPPORTED = 11,
	ELANFP_ERROR_NOT_DELETED = 12,
};

struct elanfp_event {
	__u32 kind;
	__u32 value;
	__u32 id_len;
	__u8 id[ELANFP_MAX_ID];
};

#define ELANFP_IOC_INFO _IOR(0xE7, 0, struct elanfp_info)
#define ELANFP_IOC_START _IOW(0xE7, 1, struct elanfp_start)
/* Waits. Fails with ECANCELED after a cancel, ENODEV after an unplug. */
#define ELANFP_IOC_NEXT _IOR(0xE7, 2, struct elanfp_event)
/*
 * May be called while another thread is in ELANFP_IOC_NEXT. Has no effect once
 * the reader has been told to store or erase a print: the operation then ends
 * as usual, so that no change goes unnoticed.
 */
#define ELANFP_IOC_CANCEL _IO(0xE7, 3)

#endif /* _UAPI_LINUX_ELANFP_H */
