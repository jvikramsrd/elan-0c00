// SPDX-License-Identifier: LGPL-2.1-or-later
//! The driver's protocol code on its own, so that `cargo test` can check it
//! without a kernel or a reader.
#![no_std]
#![forbid(unsafe_code)]

#[path = "../../../driver/code.rs"]
pub mod code;
#[path = "../../../driver/proto.rs"]
pub mod proto;
#[path = "../../../driver/session.rs"]
pub mod session;

pub use proto::{Request, Status, UserId, Variant};
pub use session::{Error, Event, Operation, Session};
