/*
 * Driver for ELAN match-on-chip readers (04f3:0c00 family)
 *
 * SPDX-License-Identifier: LGPL-2.1-or-later
 *
 * The protocol lives in the Rust core (see elanmoc2-core.h). This file only
 * moves its USB transfers and events in and out of libfprint. The protocol
 * was first worked out by Davide Depau, see libfprint merge request 330.
 */

#define FP_COMPONENT "elanmoc2"

#include "drivers_api.h"
#include "elanmoc2-core.h"

#define SEND_TIMEOUT_MS 5000
#define DRAIN_TIMEOUT_MS 50
#define DRAIN_LATE_MS 25
#define DRAIN_MAX_READS 8

struct _FpiDeviceElanmoc2
{
  FpDevice     parent;

  ElanSession *session;
  ElanEvent    request;      /* the transfer in flight */
  FpPrint     *enroll_print; /* owned by libfprint */
  gint         enroll_stage;
  GPtrArray   *list;

  /* Why the finger wait being stopped has ended */
  GError      *stop_error;

  guint8       drain_ep;
  guint        drain_reads;
  gint64       drain_start;
  void         (*drained) (struct _FpiDeviceElanmoc2 *self);
};

G_DECLARE_FINAL_TYPE (FpiDeviceElanmoc2, fpi_device_elanmoc2, FPI,
                      DEVICE_ELANMOC2, FpDevice);
G_DEFINE_TYPE (FpiDeviceElanmoc2, fpi_device_elanmoc2, FP_TYPE_DEVICE);

static const FpIdEntry id_table[] = {
  { .vid = 0x04f3, .pid = 0x0c00 },
  { .vid = 0x04f3, .pid = 0x0c4c },
  { .vid = 0x04f3, .pid = 0x0c5e },
  { .vid = 0, .pid = 0 },
};

static void run_session (FpiDeviceElanmoc2 *self,
                         const guint8      *reply,
                         gsize              reply_len);

static guint16
product_id (FpiDeviceElanmoc2 *self)
{
  return g_usb_device_get_pid (fpi_device_get_usb_device (FP_DEVICE (self)));
}

/* Prints */

static void
print_set_data (FpiDeviceElanmoc2 *self, FpPrint *print, const ElanEvent *event)
{
  /* fp_print_equal compares all of this data. The slot can only be part of it
   * if enrolling reports the same one that a match does later. */
  guint8 slot = elan_can_list (product_id (self)) ? event->value : 0;
  GVariant *id_var = g_variant_new_fixed_array (G_VARIANT_TYPE_BYTE,
                                                event->data, event->data_len, 1);

  fpi_print_set_type (print, FPI_PRINT_RAW);
  fpi_print_set_device_stored (print, TRUE);
  g_object_set (print, "fpi-data", g_variant_new ("(y@ay)", slot, id_var), NULL);
}

static FpPrint *
print_from_event (FpiDeviceElanmoc2 *self, const ElanEvent *event)
{
  g_autofree gchar *id = g_strndup ((const gchar *) event->data, event->data_len);
  FpPrint *print = g_object_ref_sink (fp_print_new (FP_DEVICE (self)));

  print_set_data (self, print, event);
  if (!fpi_print_fill_from_user_id (print, id))
    fp_dbg ("The print in slot %u was not made by libfprint", event->value);

  return print;
}

/* Results */

static GError *
touch_error (guint32 touch)
{
  switch (touch)
    {
    case ELAN_TOUCH_MOVE:
      return fpi_device_retry_new (FP_DEVICE_RETRY_CENTER_FINGER);

    case ELAN_TOUCH_DIRTY:
      return fpi_device_retry_new_msg (FP_DEVICE_RETRY_REMOVE_FINGER,
                                       "The sensor or the finger is dirty or wet");

    case ELAN_TOUCH_TOO_SMALL:
      return fpi_device_retry_new_msg (FP_DEVICE_RETRY_TOO_SHORT,
                                       "Cover more of the sensor");

    default:
      return fpi_device_retry_new (FP_DEVICE_RETRY_GENERAL);
    }
}

static GError *
session_error (guint32 error)
{
  switch (error)
    {
    case ELAN_ERROR_STORAGE_FULL:
      return fpi_device_error_new (FP_DEVICE_ERROR_DATA_FULL);

    case ELAN_ERROR_DUPLICATE:
      return fpi_device_error_new (FP_DEVICE_ERROR_DATA_DUPLICATE);

    case ELAN_ERROR_NOT_FOUND:
      return fpi_device_error_new (FP_DEVICE_ERROR_DATA_NOT_FOUND);

    case ELAN_ERROR_UNSUPPORTED:
      return fpi_device_error_new (FP_DEVICE_ERROR_NOT_SUPPORTED);

    case ELAN_ERROR_PROTOCOL:
    case ELAN_ERROR_NO_REPLY:
      return fpi_device_error_new (FP_DEVICE_ERROR_PROTO);

    case ELAN_ERROR_REFUSED:
      return fpi_device_error_new_msg (FP_DEVICE_ERROR_GENERAL,
                                       "The reader refused the command in its "
                                       "current state");

    case ELAN_ERROR_NOT_DELETED:
      return fpi_device_error_new_msg (FP_DEVICE_ERROR_GENERAL,
                                       "The reader did not delete the print");

    case ELAN_ERROR_INCOMPLETE_LIST:
      return fpi_device_error_new_msg (FP_DEVICE_ERROR_GENERAL,
                                       "The reader did not show all its prints");

    default:
      return fpi_device_error_new_msg (FP_DEVICE_ERROR_GENERAL,
                                       "The reader reported a failure (%u)", error);
    }
}

static void
finish (FpiDeviceElanmoc2 *self, GError *error)
{
  FpDevice *device = FP_DEVICE (self);

  g_autoptr(GPtrArray) list = g_steal_pointer (&self->list);
  FpPrint *enroll_print = g_steal_pointer (&self->enroll_print);

  g_clear_pointer (&self->session, elan_session_free);
  fpi_device_report_finger_status (device, FP_FINGER_STATUS_NONE);

  if (error)
    {
      fp_dbg ("Action failed: %s", error->message);
      fpi_device_action_error (device, error);
      return;
    }

  switch (fpi_device_get_current_action (device))
    {
    case FPI_DEVICE_ACTION_VERIFY:
      fpi_device_verify_complete (device, NULL);
      break;

    case FPI_DEVICE_ACTION_IDENTIFY:
      fpi_device_identify_complete (device, NULL);
      break;

    case FPI_DEVICE_ACTION_ENROLL:
      fpi_device_enroll_complete (device, g_object_ref (enroll_print), NULL);
      break;

    case FPI_DEVICE_ACTION_LIST:
      fpi_device_list_complete (device, g_steal_pointer (&list), NULL);
      break;

    case FPI_DEVICE_ACTION_DELETE:
      fpi_device_delete_complete (device, NULL);
      break;

    case FPI_DEVICE_ACTION_CLEAR_STORAGE:
      fpi_device_clear_storage_complete (device, NULL);
      break;

    case FPI_DEVICE_ACTION_NONE:
    case FPI_DEVICE_ACTION_PROBE:
    case FPI_DEVICE_ACTION_OPEN:
    case FPI_DEVICE_ACTION_CLOSE:
    case FPI_DEVICE_ACTION_CAPTURE:
    default:
      g_assert_not_reached ();
    }
}

/* Reports one touch to verify or identify; takes ownership of error. */
static void
report_touch (FpiDeviceElanmoc2 *self, FpPrint *print, GError *error)
{
  FpDevice *device = FP_DEVICE (self);

  if (fpi_device_get_current_action (device) == FPI_DEVICE_ACTION_VERIFY)
    {
      FpiMatchResult result = error ? FPI_MATCH_ERROR : FPI_MATCH_FAIL;
      FpPrint *expected = NULL;

      fpi_device_get_verify_data (device, &expected);
      if (print && fp_print_equal (expected, print))
        result = FPI_MATCH_SUCCESS;
      fpi_device_verify_report (device, result, print, error);
    }
  else
    {
      GPtrArray *gallery = NULL;
      FpPrint *match = NULL;
      guint index;

      fpi_device_get_identify_data (device, &gallery);
      if (print &&
          g_ptr_array_find_with_equal_func (gallery, print,
                                            (GEqualFunc) fp_print_equal, &index))
        match = g_ptr_array_index (gallery, index);
      fpi_device_identify_report (device, match, print, error);
    }
}

/* Dropping old replies
 *
 * A reply says nothing about which command it answers. One left over from an
 * earlier wait, say because fprintd died or a touch came just after a cancel,
 * would pass as the answer to the next identify: on 04f3:0c00 an accepted
 * enroll touch even reads as a match of the last person who unlocked. A USB
 * reset clears neither the reply nor the wait. So nothing may be waiting on an
 * endpoint when a command that matters is sent. */

static void drain_cb (FpiUsbTransfer *transfer,
                      FpDevice       *device,
                      gpointer        user_data,
                      GError         *error);

static void
drain_read (FpiDeviceElanmoc2 *self)
{
  FpiUsbTransfer *transfer = fpi_usb_transfer_new (FP_DEVICE (self));

  fpi_usb_transfer_fill_bulk (transfer, self->drain_ep, ELAN_MAX_REPLY);
  self->drain_start = g_get_monotonic_time ();
  fpi_usb_transfer_submit (transfer, DRAIN_TIMEOUT_MS, NULL, drain_cb, NULL);
}

static void
drain_cb (FpiUsbTransfer *transfer, FpDevice *device, gpointer user_data, GError *error)
{
  FpiDeviceElanmoc2 *self = FPI_DEVICE_ELANMOC2 (device);

  gint64 waited_ms = (g_get_monotonic_time () - self->drain_start) / 1000;
  gboolean silent = g_error_matches (error, G_USB_DEVICE_ERROR,
                                     G_USB_DEVICE_ERROR_TIMED_OUT);

  if (silent)
    g_clear_error (&error);

  /* Only silence proves that the endpoint is empty. If this process was held
   * up, the time may have run out with a reply there, so that does not count. */
  if (silent && waited_ms <= DRAIN_TIMEOUT_MS + DRAIN_LATE_MS)
    {
      self->drained (self);
    }
  else if (error)
    {
      finish (self, error);
    }
  else if (++self->drain_reads >= DRAIN_MAX_READS)
    {
      finish (self, fpi_device_error_new_msg (FP_DEVICE_ERROR_PROTO,
                                              "Could not clear the reader's "
                                              "old replies"));
    }
  else
    {
      fp_dbg ("%s", silent ? "Too slow to tell, reading again" : "Dropped an old reply");
      drain_read (self);
    }
}

static void
drain (FpiDeviceElanmoc2 *self, guint8 ep, void (*drained) (FpiDeviceElanmoc2 *))
{
  self->drain_ep = ep;
  self->drain_reads = 0;
  self->drained = drained;
  drain_read (self);
}

/* Stopping a finger wait
 *
 * The reader keeps waiting after the host gives up, so tell it to stop. An
 * 04f3:0c00 obeys without a reply. */

static void
abort_reply_cb (FpiUsbTransfer *transfer, FpDevice *device, gpointer user_data,
                GError *error)
{
  FpiDeviceElanmoc2 *self = FPI_DEVICE_ELANMOC2 (device);

  if (error)
    fp_dbg ("No reply to abort: %s", error->message);
  g_clear_error (&error);

  finish (self, g_steal_pointer (&self->stop_error));
}

static void
abort_sent_cb (FpiUsbTransfer *transfer, FpDevice *device, gpointer user_data,
               GError *error)
{
  FpiDeviceElanmoc2 *self = FPI_DEVICE_ELANMOC2 (device);
  FpiUsbTransfer *reply;

  if (error)
    {
      fp_warn ("Could not stop the reader: %s", error->message);
      g_error_free (error);
      finish (self, g_steal_pointer (&self->stop_error));
      return;
    }

  reply = fpi_usb_transfer_new (device);
  fpi_usb_transfer_fill_bulk (reply, self->request.reply_ep, self->request.reply_len);
  fpi_usb_transfer_submit (reply, self->request.timeout_ms, NULL, abort_reply_cb, NULL);
}

static void
submit_request (FpiDeviceElanmoc2 *self, FpiUsbTransferCallback callback)
{
  FpiUsbTransfer *transfer = fpi_usb_transfer_new (FP_DEVICE (self));

  transfer->short_is_error = TRUE;
  fpi_usb_transfer_fill_bulk_full (transfer, ELAN_EP_OUT,
                                   g_memdup2 (self->request.data, self->request.data_len),
                                   self->request.data_len, g_free);
  fpi_usb_transfer_submit (transfer, SEND_TIMEOUT_MS, NULL, callback, NULL);
}

static void
stop_finger_wait (FpiDeviceElanmoc2 *self, GError *error)
{
  self->stop_error = error;
  elan_abort_request (&self->request);
  submit_request (self, abort_sent_cb);
}

/* Running a session */

static void
reply_cb (FpiUsbTransfer *transfer, FpDevice *device, gpointer user_data, GError *error)
{
  FpiDeviceElanmoc2 *self = FPI_DEVICE_ELANMOC2 (device);

  if (error)
    {
      if (self->request.waits_for_finger)
        stop_finger_wait (self, error);
      else
        finish (self, error);
      return;
    }

  if (self->request.waits_for_finger)
    fpi_device_report_finger_status (device, FP_FINGER_STATUS_NONE);
  run_session (self, transfer->buffer, transfer->actual_length);
}

static void
sent_cb (FpiUsbTransfer *transfer, FpDevice *device, gpointer user_data, GError *error)
{
  FpiDeviceElanmoc2 *self = FPI_DEVICE_ELANMOC2 (device);
  FpiUsbTransfer *reply;

  if (error)
    {
      finish (self, error);
      return;
    }

  if (self->request.reply_len == 0)
    {
      run_session (self, transfer->buffer, 0);
      return;
    }

  if (self->request.waits_for_finger)
    fpi_device_report_finger_status (device, FP_FINGER_STATUS_NEEDED);

  reply = fpi_usb_transfer_new (device);
  fpi_usb_transfer_fill_bulk (reply, self->request.reply_ep, self->request.reply_len);
  fpi_usb_transfer_submit (reply, self->request.timeout_ms,
                           self->request.waits_for_finger ?
                           fpi_device_get_cancellable (device) : NULL,
                           reply_cb, NULL);
}

static void
send_request (FpiDeviceElanmoc2 *self)
{
  submit_request (self, sent_cb);
}

static void
run_session (FpiDeviceElanmoc2 *self, const guint8 *reply, gsize reply_len)
{
  FpDevice *device = FP_DEVICE (self);

  while (TRUE)
    {
      g_autoptr(FpPrint) print = NULL;
      ElanEvent event;

      elan_session_step (self->session, reply, reply_len, &event);
      reply = NULL;
      reply_len = 0;

      switch (event.kind)
        {
        case ELAN_EVENT_TRANSFER:
          self->request = event;
          if (event.waits_for_finger)
            drain (self, ELAN_EP_FINGER, send_request);
          else
            send_request (self);
          return;

        case ELAN_EVENT_BAD_TOUCH:
          if (self->enroll_print)
            fpi_device_enroll_progress (device, self->enroll_stage, NULL,
                                        touch_error (event.value));
          else
            report_touch (self, NULL, touch_error (event.value));
          break;

        case ELAN_EVENT_STAGE:
          self->enroll_stage = event.value;
          fpi_device_enroll_progress (device, self->enroll_stage, NULL, NULL);
          break;

        case ELAN_EVENT_MATCH:
          print = print_from_event (self, &event);
          report_touch (self, print, NULL);
          break;

        case ELAN_EVENT_NO_MATCH:
          report_touch (self, NULL, NULL);
          break;

        case ELAN_EVENT_PRINT:
          g_ptr_array_add (self->list, print_from_event (self, &event));
          break;

        case ELAN_EVENT_ENROLLED:
          print_set_data (self, self->enroll_print, &event);
          break;

        case ELAN_EVENT_DONE:
          finish (self, NULL);
          return;

        default:
          /* A print that is already gone counts as deleted. */
          if (event.value == ELAN_ERROR_NOT_FOUND &&
              fpi_device_get_current_action (device) == FPI_DEVICE_ACTION_DELETE)
            finish (self, NULL);
          else
            finish (self, session_error (event.value));
          return;
        }
    }
}

static void
begin_session (FpiDeviceElanmoc2 *self)
{
  run_session (self, NULL, 0);
}

static void
start_session (FpiDeviceElanmoc2 *self, ElanSession *session)
{
  /* The ID tables on both sides list the same products. */
  g_assert (session != NULL);
  g_assert (self->session == NULL);

  self->session = session;
  drain (self, ELAN_EP_REPLY, begin_session);
}

static void
old_wait_stopped_cb (FpiUsbTransfer *transfer, FpDevice *device, gpointer user_data,
                     GError *error)
{
  FpiDeviceElanmoc2 *self = FPI_DEVICE_ELANMOC2 (device);

  if (error)
    finish (self, error);
  else
    drain (self, ELAN_EP_REPLY, begin_session);
}

/* For sessions that wait for a finger. An earlier wait that nobody stopped
 * could otherwise still take a touch while the new one is being set up. */
static void
start_finger_session (FpiDeviceElanmoc2 *self, ElanSession *session)
{
  g_assert (session != NULL);
  g_assert (self->session == NULL);

  self->session = session;
  elan_abort_request (&self->request);
  submit_request (self, old_wait_stopped_cb);
}

/* Device methods */

static void
elanmoc2_probe (FpDevice *device)
{
  /* fprintd deletes saved prints that a reader does not list, so a reader that
   * cannot tell must not claim to. */
  if (!elan_can_list (product_id (FPI_DEVICE_ELANMOC2 (device))))
    fpi_device_update_features (device, FP_DEVICE_FEATURE_STORAGE_LIST, 0);

  fpi_device_probe_complete (device, NULL, NULL, NULL);
}

static void
elanmoc2_open (FpDevice *device)
{
  GUsbDevice *usb = fpi_device_get_usb_device (device);
  GError *error = NULL;

  if (g_usb_device_reset (usb, &error))
    g_usb_device_claim_interface (usb, 0, 0, &error);

  fpi_device_open_complete (device, error);
}

static void
elanmoc2_close (FpDevice *device)
{
  GError *error = NULL;

  g_usb_device_release_interface (fpi_device_get_usb_device (device), 0, 0, &error);
  fpi_device_close_complete (device, error);
}

static void
elanmoc2_identify (FpDevice *device)
{
  FpiDeviceElanmoc2 *self = FPI_DEVICE_ELANMOC2 (device);

  start_finger_session (self, elan_session_identify (product_id (self)));
}

static void
elanmoc2_enroll (FpDevice *device)
{
  FpiDeviceElanmoc2 *self = FPI_DEVICE_ELANMOC2 (device);
  g_autofree gchar *id = NULL;

  fpi_device_get_enroll_data (device, &self->enroll_print);
  self->enroll_stage = 0;
  id = fpi_print_generate_user_id (self->enroll_print);

  start_finger_session (self, elan_session_enroll (product_id (self),
                                                   (const guint8 *) id, strlen (id)));
}

static void
elanmoc2_list (FpDevice *device)
{
  FpiDeviceElanmoc2 *self = FPI_DEVICE_ELANMOC2 (device);

  self->list = g_ptr_array_new_with_free_func (g_object_unref);
  start_session (self, elan_session_list (product_id (self)));
}

static void
elanmoc2_delete (FpDevice *device)
{
  FpiDeviceElanmoc2 *self = FPI_DEVICE_ELANMOC2 (device);

  g_autoptr(GVariant) data = NULL;
  g_autoptr(GVariant) id_var = NULL;
  FpPrint *print = NULL;
  const guint8 *id;
  gsize id_len;
  guint8 slot;

  fpi_device_get_delete_data (device, &print);
  g_object_get (print, "fpi-data", &data, NULL);
  if (!data || !g_variant_is_of_type (data, G_VARIANT_TYPE ("(yay)")))
    {
      fpi_device_delete_complete (device,
                                  fpi_device_error_new (FP_DEVICE_ERROR_DATA_INVALID));
      return;
    }

  g_variant_get (data, "(y@ay)", &slot, &id_var);
  id = g_variant_get_fixed_array (id_var, &id_len, 1);
  start_session (self, elan_session_delete (product_id (self), slot, id, id_len));
}

static void
elanmoc2_clear_storage (FpDevice *device)
{
  FpiDeviceElanmoc2 *self = FPI_DEVICE_ELANMOC2 (device);

  start_session (self, elan_session_clear (product_id (self)));
}

static void
fpi_device_elanmoc2_finalize (GObject *object)
{
  FpiDeviceElanmoc2 *self = FPI_DEVICE_ELANMOC2 (object);

  g_clear_pointer (&self->session, elan_session_free);
  g_clear_pointer (&self->list, g_ptr_array_unref);
  g_clear_error (&self->stop_error);

  G_OBJECT_CLASS (fpi_device_elanmoc2_parent_class)->finalize (object);
}

static void
fpi_device_elanmoc2_init (FpiDeviceElanmoc2 *self)
{
}

static void
fpi_device_elanmoc2_class_init (FpiDeviceElanmoc2Class *klass)
{
  FpDeviceClass *dev_class = FP_DEVICE_CLASS (klass);

  G_OBJECT_CLASS (klass)->finalize = fpi_device_elanmoc2_finalize;

  dev_class->id = FP_COMPONENT;
  dev_class->full_name = "ELAN Match-on-Chip 2";
  dev_class->type = FP_DEVICE_TYPE_USB;
  dev_class->scan_type = FP_SCAN_TYPE_PRESS;
  dev_class->id_table = id_table;
  dev_class->nr_enroll_stages = ELAN_ENROLL_STAGES;
  dev_class->temp_hot_seconds = -1;

  dev_class->probe = elanmoc2_probe;
  dev_class->open = elanmoc2_open;
  dev_class->close = elanmoc2_close;
  dev_class->verify = elanmoc2_identify;
  dev_class->identify = elanmoc2_identify;
  dev_class->enroll = elanmoc2_enroll;
  dev_class->list = elanmoc2_list;
  dev_class->delete = elanmoc2_delete;
  dev_class->clear_storage = elanmoc2_clear_storage;

  fpi_device_class_auto_initialize_features (dev_class);
  dev_class->features |= FP_DEVICE_FEATURE_DUPLICATES_CHECK;
}
