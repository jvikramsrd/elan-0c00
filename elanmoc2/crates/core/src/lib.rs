// SPDX-License-Identifier: LGPL-2.1-or-later
//! Protocol core for ELAN match-on-chip readers (USB 04f3:0c00 and relatives).
//!
//! This crate performs no I/O and no allocation. A [`Session`] is a state
//! machine that says which USB transfer to do next and is fed the reply, so
//! the same code runs under libfprint's async loop, the blocking CLI, and
//! recorded traces in the tests.
#![no_std]
#![forbid(unsafe_code)]

pub mod code;
pub mod proto;
pub mod session;

pub use proto::{Request, Status, UserId, Variant};
pub use session::{Error, Event, Operation, Session};
