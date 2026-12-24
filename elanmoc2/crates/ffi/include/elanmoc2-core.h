/* SPDX-License-Identifier: LGPL-2.1-or-later */
/* C ABI of the elanmoc2 Rust core. Keep in step with crates/ffi/src/lib.rs. */
#pragma once

#include <assert.h>
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

typedef struct ElanSession ElanSession;

enum {
  ELAN_EVENT_TRANSFER = 0,  /* send data, read reply_len bytes, step (reply) */
  ELAN_EVENT_BAD_TOUCH = 1, /* value: ELAN_TOUCH_* */
  ELAN_EVENT_STAGE = 2,     /* value: touches done */
  ELAN_EVENT_MATCH = 3,     /* value: slot, data: user ID */
  ELAN_EVENT_NO_MATCH = 4,
  ELAN_EVENT_PRINT = 5,     /* value: slot, data: user ID */
  ELAN_EVENT_ENROLLED = 6,  /* value: slot if elan_can_list, data: user ID */
  ELAN_EVENT_DONE = 7,
  ELAN_EVENT_FAILED = 8,    /* value: ELAN_ERROR_* */
};

enum {
  ELAN_TOUCH_MOVE = 0,
  ELAN_TOUCH_DIRTY = 1,
  ELAN_TOUCH_TOO_SMALL = 2,
  ELAN_TOUCH_MISMATCH = 3,
};

enum {
  ELAN_ERROR_PROTOCOL = 0,
  ELAN_ERROR_NO_REPLY = 1,
  ELAN_ERROR_REFUSED = 2,
  ELAN_ERROR_DEVICE = 3,
  ELAN_ERROR_STORAGE_FULL = 4,
  ELAN_ERROR_DUPLICATE = 5,
  ELAN_ERROR_NOT_FOUND = 6,
  ELAN_ERROR_INCOMPLETE_LIST = 7,
  ELAN_ERROR_NOT_CLEARED = 8,
  ELAN_ERROR_TOO_MANY_RETRIES = 9,
  ELAN_ERROR_INTERNAL = 10,
  ELAN_ERROR_UNSUPPORTED = 11,
  ELAN_ERROR_NOT_DELETED = 12,
};

typedef struct
{
  uint32_t kind;
  uint32_t value;
  uint32_t timeout_ms;       /* 0 waits until cancelled */
  uint8_t  reply_len;        /* 0: no reply */
  uint8_t  reply_ep;
  uint8_t  waits_for_finger;
  uint8_t  data_len;
  uint8_t  data[72];
} ElanEvent;

static_assert (sizeof (ElanEvent) == 88, "ElanEvent must match the Rust side");

#define ELAN_EP_OUT 0x01
#define ELAN_EP_REPLY 0x83
#define ELAN_EP_FINGER 0x84
#define ELAN_MAX_REPLY 128 /* any reply, rounded up to whole packets */
#define ELAN_ENROLL_STAGES 8

/* All return NULL if the product ID is not supported. */
ElanSession *elan_session_identify (uint16_t product_id);
ElanSession *elan_session_enroll (uint16_t       product_id,
                                  const uint8_t *user_id,
                                  size_t         user_id_len);
ElanSession *elan_session_list (uint16_t product_id);
ElanSession *elan_session_delete (uint16_t       product_id,
                                  uint8_t        slot,
                                  const uint8_t *user_id,
                                  size_t         user_id_len);
ElanSession *elan_session_clear (uint16_t product_id);
void elan_session_free (ElanSession *session);

/* reply is NULL to start and after every event other than a transfer. After a
 * transfer it must not be NULL, even when reply_len is 0. */
void elan_session_step (ElanSession   *session,
                        const uint8_t *reply,
                        size_t         reply_len,
                        ElanEvent     *event);

/* Whether the reader can list its prints and tells where it stores them. If
 * not, prints are only known by their user ID and delete ignores the slot. */
bool elan_can_list (uint16_t product_id);

/* The command that stops a pending finger wait. */
void elan_abort_request (ElanEvent *event);
