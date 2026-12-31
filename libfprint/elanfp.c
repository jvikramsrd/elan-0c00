/*
 * Driver for ELAN match-on-chip readers behind the kernel's elanfp driver
 *
 * SPDX-License-Identifier: LGPL-2.1-or-later
 *
 * The kernel driver runs whole operations on the reader and keeps every other
 * program away from it. This file asks it for them through /dev/elanfp and
 * passes the events on to libfprint.
 */

#define FP_COMPONENT "elanmoc2"

#include <errno.h>
#include <fcntl.h>
#include <sys/ioctl.h>
#include <unistd.h>

#include "drivers_api.h"
#include "elanfp.h"

#define DEVICE_NODE "/dev/elanfp"
#define ENROLL_STAGES 8

struct _FpiDeviceElanmoc2
{
  FpDevice            parent;

  int                 fd;
  struct elanfp_start start;
  FpPrint            *enroll_print; /* owned by libfprint */
  gint                enroll_stage;
  GPtrArray          *list;
};

G_DECLARE_FINAL_TYPE (FpiDeviceElanmoc2, fpi_device_elanmoc2, FPI,
                      DEVICE_ELANMOC2, FpDevice);
G_DEFINE_TYPE (FpiDeviceElanmoc2, fpi_device_elanmoc2, FP_TYPE_DEVICE);

static const FpIdEntry id_table[] = {
  { .vid = 0x04f3, .pid = 0x0c00 },
  { .vid = 0x04f3, .pid = 0x0c4c },
  { .vid = 0, .pid = 0 },
};

static gboolean
can_list (FpiDeviceElanmoc2 *self)
{
  return g_usb_device_get_pid (fpi_device_get_usb_device (FP_DEVICE (self))) != 0x0c00;
}

/* Prints */

static void
print_set_data (FpiDeviceElanmoc2 *self, FpPrint *print, const struct elanfp_event *event)
{
  /* fp_print_equal compares all of this data. The slot can only be part of it
   * if enrolling reports the same one that a match does later. */
  guint8 slot = can_list (self) ? event->value : 0;
  GVariant *id_var = g_variant_new_fixed_array (G_VARIANT_TYPE_BYTE,
                                                event->id, event->id_len, 1);

  fpi_print_set_type (print, FPI_PRINT_RAW);
  fpi_print_set_device_stored (print, TRUE);
  g_object_set (print, "fpi-data", g_variant_new ("(y@ay)", slot, id_var), NULL);
}

static FpPrint *
print_from_event (FpiDeviceElanmoc2 *self, const struct elanfp_event *event)
{
  g_autofree gchar *id = g_strndup ((const gchar *) event->id, event->id_len);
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
    case ELANFP_TOUCH_MOVE:
      return fpi_device_retry_new (FP_DEVICE_RETRY_CENTER_FINGER);

    case ELANFP_TOUCH_DIRTY:
      return fpi_device_retry_new_msg (FP_DEVICE_RETRY_REMOVE_FINGER,
                                       "The sensor or the finger is dirty or wet");

    case ELANFP_TOUCH_TOO_SMALL:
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
    case ELANFP_ERROR_STORAGE_FULL:
      return fpi_device_error_new (FP_DEVICE_ERROR_DATA_FULL);

    case ELANFP_ERROR_DUPLICATE:
      return fpi_device_error_new (FP_DEVICE_ERROR_DATA_DUPLICATE);

    case ELANFP_ERROR_NOT_FOUND:
      return fpi_device_error_new (FP_DEVICE_ERROR_DATA_NOT_FOUND);

    case ELANFP_ERROR_UNSUPPORTED:
      return fpi_device_error_new (FP_DEVICE_ERROR_NOT_SUPPORTED);

    case ELANFP_ERROR_PROTOCOL:
    case ELANFP_ERROR_NO_REPLY:
      return fpi_device_error_new (FP_DEVICE_ERROR_PROTO);

    case ELANFP_ERROR_REFUSED:
      return fpi_device_error_new_msg (FP_DEVICE_ERROR_GENERAL,
                                       "The reader refused the command in its "
                                       "current state");

    case ELANFP_ERROR_NOT_DELETED:
      return fpi_device_error_new_msg (FP_DEVICE_ERROR_GENERAL,
                                       "The reader did not delete the print");

    case ELANFP_ERROR_INCOMPLETE_LIST:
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
      if (!enroll_print)
        {
          fpi_device_action_error (device, fpi_device_error_new (FP_DEVICE_ERROR_PROTO));
          break;
        }
      fpi_device_enroll_complete (device, g_object_ref (enroll_print), NULL);
      break;

    case FPI_DEVICE_ACTION_LIST:
      if (!list)
        {
          fpi_device_action_error (device, fpi_device_error_new (FP_DEVICE_ERROR_PROTO));
          break;
        }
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

/* Talking to the kernel. The calls can wait, so they run in another thread. */

static void next_event (FpiDeviceElanmoc2 *self);

static GError *
errno_error (int error)
{
  switch (error)
    {
    case ECANCELED:
      return g_error_new_literal (G_IO_ERROR, G_IO_ERROR_CANCELLED,
                                  "The operation was cancelled");

    case ENODEV:
      return fpi_device_error_new (FP_DEVICE_ERROR_REMOVED);

    case EBUSY:
      return fpi_device_error_new (FP_DEVICE_ERROR_BUSY);

    case EPROTO:
    case EOVERFLOW:
      return fpi_device_error_new (FP_DEVICE_ERROR_PROTO);

    default:
      return fpi_device_error_new_msg (FP_DEVICE_ERROR_GENERAL,
                                       "The kernel driver failed: %s",
                                       g_strerror (error));
    }
}

static int
retry_ioctl (int fd, unsigned long request, void *data)
{
  int result;

  do
    result = ioctl (fd, request, data);
  while (result < 0 && errno == EINTR);

  return result;
}

static void
handle_event (FpiDeviceElanmoc2 *self, const struct elanfp_event *event)
{
  FpDevice *device = FP_DEVICE (self);

  g_autoptr(FpPrint) print = NULL;

  fpi_device_report_finger_status (device,
                                   event->kind == ELANFP_EVENT_TOUCH ?
                                   FP_FINGER_STATUS_NEEDED : FP_FINGER_STATUS_NONE);

  switch (event->kind)
    {
    case ELANFP_EVENT_TOUCH:
      break;

    case ELANFP_EVENT_BAD_TOUCH:
      if (self->enroll_print)
        fpi_device_enroll_progress (device, self->enroll_stage, NULL,
                                    touch_error (event->value));
      else
        report_touch (self, NULL, touch_error (event->value));
      break;

    case ELANFP_EVENT_STAGE:
      if (!self->enroll_print)
        {
          finish (self, fpi_device_error_new (FP_DEVICE_ERROR_PROTO));
          return;
        }
      self->enroll_stage = event->value;
      fpi_device_enroll_progress (device, self->enroll_stage, NULL, NULL);
      break;

    case ELANFP_EVENT_MATCH:
      if (fpi_device_get_current_action (device) != FPI_DEVICE_ACTION_VERIFY &&
          fpi_device_get_current_action (device) != FPI_DEVICE_ACTION_IDENTIFY)
        {
          finish (self, fpi_device_error_new (FP_DEVICE_ERROR_PROTO));
          return;
        }
      print = print_from_event (self, event);
      report_touch (self, print, NULL);
      break;

    case ELANFP_EVENT_NO_MATCH:
      if (fpi_device_get_current_action (device) != FPI_DEVICE_ACTION_VERIFY &&
          fpi_device_get_current_action (device) != FPI_DEVICE_ACTION_IDENTIFY)
        {
          finish (self, fpi_device_error_new (FP_DEVICE_ERROR_PROTO));
          return;
        }
      report_touch (self, NULL, NULL);
      break;

    case ELANFP_EVENT_PRINT:
      if (!self->list)
        {
          finish (self, fpi_device_error_new (FP_DEVICE_ERROR_PROTO));
          return;
        }
      g_ptr_array_add (self->list, print_from_event (self, event));
      break;

    case ELANFP_EVENT_ENROLLED:
      if (!self->enroll_print)
        {
          finish (self, fpi_device_error_new (FP_DEVICE_ERROR_PROTO));
          return;
        }
      print_set_data (self, self->enroll_print, event);
      break;

    case ELANFP_EVENT_DONE:
      finish (self, NULL);
      return;

    case ELANFP_EVENT_FAILED:
      /* A print that is already gone counts as deleted. */
      if (event->value == ELANFP_ERROR_NOT_FOUND &&
          fpi_device_get_current_action (device) == FPI_DEVICE_ACTION_DELETE)
        finish (self, NULL);
      else
        finish (self, session_error (event->value));
      return;

    default:
      finish (self, fpi_device_error_new (FP_DEVICE_ERROR_PROTO));
      return;
    }

  next_event (self);
}

static void
next_event_thread (GTask *task, gpointer source, gpointer data, GCancellable *unused)
{
  struct elanfp_event *event = g_new0 (struct elanfp_event, 1);

  if (retry_ioctl (FPI_DEVICE_ELANMOC2 (source)->fd, ELANFP_IOC_NEXT, event) < 0)
    {
      g_task_return_error (task, errno_error (errno));
      g_free (event);
    }
  else
    {
      g_task_return_pointer (task, event, g_free);
    }
}

static void
next_event_cb (GObject *source, GAsyncResult *result, gpointer user_data)
{
  FpiDeviceElanmoc2 *self = FPI_DEVICE_ELANMOC2 (source);
  GError *error = NULL;
  g_autofree struct elanfp_event *event = g_task_propagate_pointer (G_TASK (result), &error);

  if (error)
    finish (self, error);
  else if (event->id_len > sizeof (event->id))
    finish (self, fpi_device_error_new (FP_DEVICE_ERROR_PROTO));
  else
    handle_event (self, event);
}

static void
next_event (FpiDeviceElanmoc2 *self)
{
  g_autoptr(GTask) task = g_task_new (self, NULL, next_event_cb, NULL);

  g_task_run_in_thread (task, next_event_thread);
}

static void
elanmoc2_cancel (FpDevice *device)
{
  FpiDeviceElanmoc2 *self = FPI_DEVICE_ELANMOC2 (device);

  if (self->fd < 0)
    return;
  if (ioctl (self->fd, ELANFP_IOC_CANCEL) < 0)
    fp_warn ("Could not cancel: %s", g_strerror (errno));
}

static void
start_thread (GTask *task, gpointer source, gpointer data, GCancellable *unused)
{
  FpiDeviceElanmoc2 *self = FPI_DEVICE_ELANMOC2 (source);

  if (retry_ioctl (self->fd, ELANFP_IOC_START, &self->start) < 0)
    g_task_return_error (task, errno_error (errno));
  else
    g_task_return_boolean (task, TRUE);
}

static void
start_cb (GObject *source, GAsyncResult *result, gpointer user_data)
{
  FpiDeviceElanmoc2 *self = FPI_DEVICE_ELANMOC2 (source);
  GError *error = NULL;

  if (!g_task_propagate_boolean (G_TASK (result), &error))
    {
      finish (self, error);
      return;
    }

  /* Starting forgets a cancel that came before it. */
  if (fpi_device_action_is_cancelled (FP_DEVICE (self)))
    elanmoc2_cancel (FP_DEVICE (self));
  next_event (self);
}

static void
start (FpiDeviceElanmoc2     *self,
       enum elanfp_operation  operation,
       guint8                 slot,
       const guint8          *id,
       gsize                  id_len)
{
  g_autoptr(GTask) task = g_task_new (self, NULL, start_cb, NULL);

  /* The kernel cuts the ID to what the reader can store in any case. */
  id_len = MIN (id_len, sizeof (self->start.id));
  self->start = (struct elanfp_start) {
    .operation = operation,
    .slot = slot,
    .id_len = id_len,
  };
  if (id_len > 0)
    memcpy (self->start.id, id, id_len);

  g_task_run_in_thread (task, start_thread);
}

/* Device methods */

static void
elanmoc2_probe (FpDevice *device)
{
  /* fprintd deletes saved prints that a reader does not list, so a reader that
   * cannot tell must not claim to. */
  if (!can_list (FPI_DEVICE_ELANMOC2 (device)))
    fpi_device_update_features (device, FP_DEVICE_FEATURE_STORAGE_LIST, 0);

  fpi_device_probe_complete (device, NULL, NULL, NULL);
}

static void
close_node (FpiDeviceElanmoc2 *self)
{
  if (self->fd >= 0)
    close (self->fd);
  self->fd = -1;
}

static void
elanmoc2_open (FpDevice *device)
{
  FpiDeviceElanmoc2 *self = FPI_DEVICE_ELANMOC2 (device);
  GUsbDevice *usb = fpi_device_get_usb_device (device);
  struct elanfp_info info = { 0 };
  GError *error = NULL;

  self->fd = open (DEVICE_NODE, O_RDWR | O_CLOEXEC);
  if (self->fd < 0 && errno == ENOENT)
    error = fpi_device_error_new_msg (FP_DEVICE_ERROR_NOT_SUPPORTED,
                                      "The elanfp kernel module is not loaded");
  else if (self->fd < 0 || retry_ioctl (self->fd, ELANFP_IOC_INFO, &info) < 0)
    error = errno_error (errno);
  else if (info.abi != ELANFP_ABI_VERSION ||
           info.enroll_stages != ENROLL_STAGES ||
           info.vendor != g_usb_device_get_vid (usb) ||
           info.product != g_usb_device_get_pid (usb) ||
           !!(info.flags & ELANFP_FLAG_CAN_LIST) != !!can_list (self))
    error = fpi_device_error_new_msg (FP_DEVICE_ERROR_NOT_SUPPORTED,
                                      "The elanfp kernel module does not fit "
                                      "this libfprint or this reader");

  if (error)
    close_node (self);
  fpi_device_open_complete (device, error);
}

static void
elanmoc2_close (FpDevice *device)
{
  close_node (FPI_DEVICE_ELANMOC2 (device));
  fpi_device_close_complete (device, NULL);
}

static void
elanmoc2_identify (FpDevice *device)
{
  start (FPI_DEVICE_ELANMOC2 (device), ELANFP_OP_IDENTIFY, 0, NULL, 0);
}

static void
elanmoc2_enroll (FpDevice *device)
{
  FpiDeviceElanmoc2 *self = FPI_DEVICE_ELANMOC2 (device);
  g_autofree gchar *id = NULL;

  fpi_device_get_enroll_data (device, &self->enroll_print);
  self->enroll_stage = 0;
  id = fpi_print_generate_user_id (self->enroll_print);
  start (self, ELANFP_OP_ENROLL, 0, (const guint8 *) id, strlen (id));
}

static void
elanmoc2_list (FpDevice *device)
{
  FpiDeviceElanmoc2 *self = FPI_DEVICE_ELANMOC2 (device);

  self->list = g_ptr_array_new_with_free_func (g_object_unref);
  start (self, ELANFP_OP_LIST, 0, NULL, 0);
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
  start (self, ELANFP_OP_DELETE, slot, id, id_len);
}

static void
elanmoc2_clear_storage (FpDevice *device)
{
  start (FPI_DEVICE_ELANMOC2 (device), ELANFP_OP_CLEAR, 0, NULL, 0);
}

static void
fpi_device_elanmoc2_finalize (GObject *object)
{
  FpiDeviceElanmoc2 *self = FPI_DEVICE_ELANMOC2 (object);

  close_node (self);
  g_clear_pointer (&self->list, g_ptr_array_unref);

  G_OBJECT_CLASS (fpi_device_elanmoc2_parent_class)->finalize (object);
}

static void
fpi_device_elanmoc2_init (FpiDeviceElanmoc2 *self)
{
  self->fd = -1;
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
  dev_class->nr_enroll_stages = ENROLL_STAGES;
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
  dev_class->cancel = elanmoc2_cancel;

  fpi_device_class_auto_initialize_features (dev_class);
  dev_class->features |= FP_DEVICE_FEATURE_DUPLICATES_CHECK;
}
