// SPDX-License-Identifier: LGPL-2.1-or-later
//! Numbers for events and errors, shared by the C interface of the library
//! (`elanmoc2-core.h`) and that of the kernel driver (`elanfp.h`).

use crate::proto::{Status, UserId};
use crate::session::Error;
use crate::session::Event;

/// An event as `(kind, value, user ID)`. Kind 0 is a transfer.
pub fn event(event: &Event) -> (u32, u32, Option<&UserId>) {
    match event {
        Event::Transfer(_) => (0, 0, None),
        Event::BadTouch(status) => (1, touch(*status), None),
        Event::Stage(stage) => (2, u32::from(*stage), None),
        Event::Match { slot, id } => (3, u32::from(*slot), Some(id)),
        Event::NoMatch => (4, 0, None),
        Event::Print { slot, id } => (5, u32::from(*slot), Some(id)),
        Event::Enrolled { slot, id } => (6, u32::from(slot.unwrap_or(0)), Some(id)),
        Event::Done => (7, 0, None),
        Event::Failed(error) => (8, failure(*error), None),
    }
}

fn touch(status: Status) -> u32 {
    match status {
        Status::SensorDirty => 1,
        Status::NotEnoughSurface => 2,
        Status::NotEnrolled => 3,
        _ => 0,
    }
}

fn failure(error: Error) -> u32 {
    match error {
        Error::Protocol => 0,
        Error::NoReply => 1,
        Error::Refused => 2,
        Error::Device(_) => 3,
        Error::StorageFull => 4,
        Error::Duplicate => 5,
        Error::NotFound => 6,
        Error::IncompleteList => 7,
        Error::NotCleared => 8,
        Error::TooManyRetries => 9,
        Error::Misuse => 10,
        Error::Unsupported => 11,
        Error::NotDeleted => 12,
    }
}
