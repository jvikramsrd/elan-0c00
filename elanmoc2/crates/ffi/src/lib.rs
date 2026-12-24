// SPDX-License-Identifier: LGPL-2.1-or-later
//! C ABI over `elanmoc2-core`. See `include/elanmoc2-core.h`.

use std::panic::{catch_unwind, AssertUnwindSafe};

use elanmoc2_core::{code, Event, Operation, Request, Session, UserId, Variant};

/// Mirrors `ElanEvent` in the header.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ElanEvent {
    pub kind: u32,
    pub value: u32,
    pub timeout_ms: u32,
    pub reply_len: u8,
    pub reply_ep: u8,
    pub waits_for_finger: u8,
    pub data_len: u8,
    pub data: [u8; 72],
}

const _: () = assert!(std::mem::size_of::<ElanEvent>() == 88);

const FAILED: u32 = 8;
const ERROR_INTERNAL: u32 = 10;

impl ElanEvent {
    fn new(kind: u32, value: u32, data: &[u8]) -> Self {
        let mut event = Self {
            kind,
            value,
            timeout_ms: 0,
            reply_len: 0,
            reply_ep: 0,
            waits_for_finger: 0,
            data_len: data.len() as u8,
            data: [0; 72],
        };
        event.data[..data.len()].copy_from_slice(data);
        event
    }

    fn transfer(request: &Request) -> Self {
        Self {
            timeout_ms: request.timeout_ms,
            reply_len: request.reply_len,
            reply_ep: request.reply_ep,
            waits_for_finger: request.waits_for_finger().into(),
            ..Self::new(0, 0, request.as_bytes())
        }
    }
}

impl From<Event> for ElanEvent {
    fn from(event: Event) -> Self {
        if let Event::Transfer(request) = &event {
            return Self::transfer(request);
        }
        let (kind, value, id) = code::event(&event);
        Self::new(kind, value, id.map_or(&[], |id| id.as_bytes()))
    }
}

fn create(product_id: u16, operation: impl FnOnce(Variant) -> Operation) -> *mut Session {
    match Variant::from_product_id(product_id) {
        Some(variant) => Box::into_raw(Box::new(Session::new(operation(variant), variant))),
        None => std::ptr::null_mut(),
    }
}

/// # Safety
/// `data` must be null or valid for reads of `len` bytes.
unsafe fn bytes<'a>(data: *const u8, len: usize) -> &'a [u8] {
    if data.is_null() || len == 0 {
        &[]
    } else {
        // SAFETY: guaranteed by the caller.
        unsafe { std::slice::from_raw_parts(data, len) }
    }
}

#[no_mangle]
pub extern "C" fn elan_session_identify(product_id: u16) -> *mut Session {
    create(product_id, |_| Operation::Identify)
}

/// # Safety
/// `user_id` must be null or valid for reads of `user_id_len` bytes.
#[no_mangle]
pub unsafe extern "C" fn elan_session_enroll(
    product_id: u16,
    user_id: *const u8,
    user_id_len: usize,
) -> *mut Session {
    // SAFETY: guaranteed by the caller.
    let id = unsafe { bytes(user_id, user_id_len) };
    create(product_id, |variant| Operation::Enroll(UserId::new(id, variant)))
}

#[no_mangle]
pub extern "C" fn elan_session_list(product_id: u16) -> *mut Session {
    create(product_id, |_| Operation::List)
}

/// # Safety
/// `user_id` must be null or valid for reads of `user_id_len` bytes.
#[no_mangle]
pub unsafe extern "C" fn elan_session_delete(
    product_id: u16,
    slot: u8,
    user_id: *const u8,
    user_id_len: usize,
) -> *mut Session {
    // SAFETY: guaranteed by the caller.
    let id = unsafe { bytes(user_id, user_id_len) };
    create(product_id, |variant| Operation::Delete { slot, id: UserId::new(id, variant) })
}

#[no_mangle]
pub extern "C" fn elan_session_clear(product_id: u16) -> *mut Session {
    create(product_id, |_| Operation::Clear)
}

/// # Safety
/// `session` must be null or come from an `elan_session_*` constructor, and
/// must not be used afterwards.
#[no_mangle]
pub unsafe extern "C" fn elan_session_free(session: *mut Session) {
    if !session.is_null() {
        // SAFETY: the pointer came from `Box::into_raw` and is given up here.
        drop(unsafe { Box::from_raw(session) });
    }
}

/// # Safety
/// `session` must be a live session, `reply` null or valid for reads of
/// `reply_len` bytes, and `event` valid for writes.
#[no_mangle]
pub unsafe extern "C" fn elan_session_step(
    session: *mut Session,
    reply: *const u8,
    reply_len: usize,
    event: *mut ElanEvent,
) {
    // SAFETY: guaranteed by the caller.
    let session = unsafe { &mut *session };
    // SAFETY: guaranteed by the caller.
    let reply = (!reply.is_null()).then(|| unsafe { bytes(reply, reply_len) });
    // Unwinding into C is not allowed; a bug here must not take fprintd down.
    let result = catch_unwind(AssertUnwindSafe(|| ElanEvent::from(session.step(reply))))
        .unwrap_or_else(|_| ElanEvent::new(FAILED, ERROR_INTERNAL, &[]));
    // SAFETY: guaranteed by the caller.
    unsafe { event.write(result) };
}

/// Whether the reader can list its templates and tells where it stores them.
#[no_mangle]
pub extern "C" fn elan_can_list(product_id: u16) -> bool {
    Variant::from_product_id(product_id).is_some_and(Variant::can_list)
}

/// # Safety
/// `event` must be valid for writes.
#[no_mangle]
pub unsafe extern "C" fn elan_abort_request(event: *mut ElanEvent) {
    // SAFETY: guaranteed by the caller.
    unsafe { event.write(ElanEvent::transfer(&Request::abort())) };
}
