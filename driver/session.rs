// SPDX-License-Identifier: LGPL-2.1+
//! Operations as state machines.

use crate::proto::{self, Request, SlotInfo, Status, UserId, Variant, ENROLL_STAGES, SLOTS};

/// Extra tries when the chip answers a harmless query with an empty packet.
const EMPTY_REPLY_RETRIES: u8 = 3;
/// Bad touches in a row before enrolling gives up. Stops a chip that rejects
/// instantly from spinning the host.
const MAX_BAD_TOUCHES: u8 = 30;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Operation {
    /// Match one touch against the templates on the chip.
    Identify,
    /// Store a new finger under the given ID.
    Enroll(UserId),
    /// Report every stored template.
    List,
    /// Remove one template. A reader that cannot list goes by the ID alone.
    Delete { slot: u8, id: UserId },
    /// Remove all templates, including ones made by other systems.
    Clear,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// A reply did not follow the protocol.
    Protocol,
    /// The chip kept sending empty replies.
    NoReply,
    /// The chip refused the command in its current state.
    Refused,
    /// The chip reported a status this driver does not know.
    Device(u8),
    StorageFull,
    /// The finger is already stored.
    Duplicate,
    /// The template to delete does not exist.
    NotFound,
    /// Fewer templates could be read than the chip says it has.
    IncompleteList,
    /// The chip accepted a delete but has as many templates as before.
    NotDeleted,
    /// The chip still has templates after an erase.
    NotCleared,
    /// This reader cannot do that.
    Unsupported,
    /// Too many bad touches in a row.
    TooManyRetries,
    /// `step` was called out of order.
    Misuse,
}

/// What the caller must do next.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    /// Do this transfer, then pass the reply to [`Session::step`].
    Transfer(Request),
    /// The touch was not usable. Identify ends after this; enroll goes on.
    BadTouch(Status),
    /// This many enroll touches are done.
    Stage(u8),
    /// The finger matches the template in `slot`.
    Match { slot: u8, id: UserId },
    /// The finger matches no template.
    NoMatch,
    /// One stored template (list).
    Print { slot: u8, id: UserId },
    /// The new finger was stored under `id`. The slot is `None` if the chip
    /// chose it, see [`Variant::LastMatch`].
    Enrolled { slot: Option<u8>, id: UserId },
    /// Finished successfully.
    Done,
    /// Finished with an error.
    Failed(Error),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Start,
    Count,
    Identify,
    MatchInfo {
        slot: u8,
    },
    /// Enroll: looking for a free slot.
    FindSlot {
        slot: u8,
        count: u8,
    },
    /// Enroll: send the next touch request.
    NextTouch {
        slot: u8,
    },
    Touch {
        slot: u8,
    },
    Duplicate {
        slot: u8,
    },
    Commit {
        slot: u8,
    },
    /// List: reading `slot`, `found` templates so far.
    ListSlot {
        slot: u8,
        count: u8,
        found: u8,
    },
    /// List: a template was just reported; go on after `slot`.
    ListNext {
        slot: u8,
        count: u8,
        found: u8,
    },
    Delete {
        count: u8,
    },
    CountAfterDelete {
        before: u8,
    },
    Wiped,
    CountAfterWipe,
    Finishing,
    Finished,
}

/// One running operation.
///
/// Call [`step`](Self::step) with `None` to start and after every event other
/// than [`Event::Transfer`]; after a transfer, call it with the reply (empty
/// if the request has no reply). Stop at `Done` or `Failed`.
#[derive(Debug)]
pub struct Session {
    operation: Operation,
    variant: Variant,
    state: State,
    pending: Option<Request>,
    empty_replies: u8,
    stage: u8,
    bad_touches: u8,
}

impl Session {
    pub fn new(operation: Operation, variant: Variant) -> Self {
        Self {
            operation,
            variant,
            state: State::Start,
            pending: None,
            empty_replies: 0,
            stage: 0,
            bad_touches: 0,
        }
    }

    /// Whether the operation can still be given up. Once the reader has been told
    /// to store or erase something, it does so whatever happens here, and the
    /// caller must hear about it.
    pub fn can_cancel(&self) -> bool {
        match self.state {
            State::Commit { .. }
            | State::Delete { .. }
            | State::CountAfterDelete { .. }
            | State::Wiped
            | State::CountAfterWipe => false,
            State::Finishing => !matches!(self.operation, Operation::Enroll(_)),
            _ => true,
        }
    }

    pub fn step(&mut self, reply: Option<&[u8]>) -> Event {
        let result = match (self.pending.take(), reply) {
            (Some(request), Some(reply)) => self.on_reply(request, reply),
            (None, None) => self.advance(),
            _ => Err(Error::Misuse),
        };
        let event = result.unwrap_or_else(|error| {
            self.state = State::Finished;
            Event::Failed(error)
        });
        if let Event::Transfer(request) = event {
            self.pending = Some(request);
        }
        event
    }

    fn send(&mut self, request: Request, next: State) -> Result<Event, Error> {
        self.state = next;
        self.empty_replies = 0;
        Ok(Event::Transfer(request))
    }

    fn emit(&mut self, event: Event, next: State) -> Result<Event, Error> {
        self.state = next;
        Ok(event)
    }

    /// Moves on when no reply is due.
    fn advance(&mut self) -> Result<Event, Error> {
        match self.state {
            State::Start => match self.operation {
                Operation::Clear => self.send(Request::wipe(), State::Wiped),
                Operation::List if !self.variant.can_list() => Err(Error::Unsupported),
                Operation::Delete { slot, .. } if self.variant.can_list() && slot >= SLOTS => {
                    Err(Error::NotFound)
                }
                _ => self.send(Request::enrolled_count(), State::Count),
            },
            State::NextTouch { slot } => self.next_touch(slot),
            State::ListNext { slot, count, found } => self.list_after(slot, count, found),
            State::Finishing => self.emit(Event::Done, State::Finished),
            _ => Err(Error::Misuse),
        }
    }

    fn on_reply(&mut self, request: Request, reply: &[u8]) -> Result<Event, Error> {
        // Some chips now and then answer a query with a zero-length packet.
        // Repeating is only safe for commands that change nothing.
        let query = matches!(
            self.state,
            State::Count
                | State::CountAfterDelete { .. }
                | State::CountAfterWipe
                | State::MatchInfo { .. }
                | State::FindSlot { .. }
                | State::ListSlot { .. }
        );
        if reply.is_empty() && request.reply_len > 0 {
            if query && self.empty_replies < EMPTY_REPLY_RETRIES {
                self.empty_replies += 1;
                return Ok(Event::Transfer(request));
            }
            return Err(Error::NoReply);
        }

        // Slot info can be refused with a short reply. Anything else of the
        // wrong size answers some other command.
        let may_be_short = matches!(
            self.state,
            State::MatchInfo { .. } | State::FindSlot { .. } | State::ListSlot { .. }
        );
        if reply.len() != usize::from(request.reply_len) && !may_be_short {
            return Err(Error::Protocol);
        }

        match self.state {
            State::Count => {
                let count = count(reply)?;
                self.on_count(count)
            }
            State::Identify => match status(reply)? {
                Status::Ok(slot) if slot < SLOTS => self.send(
                    Request::slot_info(slot, self.variant),
                    State::MatchInfo { slot },
                ),
                Status::Ok(_) => Err(Error::Protocol),
                Status::NotEnrolled => self.emit(Event::NoMatch, State::Finishing),
                other => {
                    let event = bad_touch(other)?;
                    self.emit(event, State::Finishing)
                }
            },
            State::MatchInfo { slot } => match self.slot_info(reply)? {
                SlotInfo::Used(id) => self.emit(Event::Match { slot, id }, State::Finishing),
                // A match without an ID cannot be tied to a user: not a match.
                SlotInfo::Empty => self.emit(Event::NoMatch, State::Finishing),
                SlotInfo::Refused => Err(Error::Refused),
            },
            State::FindSlot { slot, count } => match self.slot_info(reply)? {
                SlotInfo::Empty => self.next_touch(slot),
                SlotInfo::Used(_) if slot + 1 < SLOTS => self.send(
                    Request::slot_info(slot + 1, self.variant),
                    State::FindSlot {
                        slot: slot + 1,
                        count,
                    },
                ),
                // Either the chip hides slot info, or labels left over from an
                // erase make every slot look used. The count is all there is.
                SlotInfo::Used(_) | SlotInfo::Refused => self.next_touch(count),
            },
            State::Touch { slot } => self.on_touch(slot, status(reply)?),
            State::Duplicate { slot } => match (status(reply)?, self.operation) {
                (Status::Ok(0), Operation::Enroll(id)) => {
                    self.send(Request::commit(slot, &id), State::Commit { slot })
                }
                (Status::Ok(0), _) => Err(Error::Misuse),
                (Status::Refused, _) => Err(Error::Refused),
                _ => Err(Error::Duplicate),
            },
            State::Commit { slot } => {
                accepted(status(reply)?)?;
                let Operation::Enroll(id) = self.operation else {
                    return Err(Error::Misuse);
                };
                let slot = self.variant.can_list().then_some(slot);
                self.emit(Event::Enrolled { slot, id }, State::Finishing)
            }
            State::ListSlot { slot, count, found } => match self.slot_info(reply)? {
                SlotInfo::Used(id) => self.emit(
                    Event::Print { slot, id },
                    State::ListNext {
                        slot,
                        count,
                        found: found + 1,
                    },
                ),
                SlotInfo::Empty => self.list_after(slot, count, found),
                SlotInfo::Refused => Err(Error::Refused),
            },
            State::Delete { count } => {
                accepted(status(reply)?)?;
                self.send(
                    Request::enrolled_count(),
                    State::CountAfterDelete { before: count },
                )
            }
            // A finger that still unlocks after it was removed must not go
            // unnoticed.
            State::CountAfterDelete { before } => {
                if count(reply)? < before {
                    self.emit(Event::Done, State::Finished)
                } else {
                    Err(Error::NotDeleted)
                }
            }
            State::Wiped => self.send(Request::enrolled_count_after_wipe(), State::CountAfterWipe),
            State::CountAfterWipe => match count(reply)? {
                0 => self.emit(Event::Done, State::Finished),
                _ => Err(Error::NotCleared),
            },
            State::Start
            | State::NextTouch { .. }
            | State::ListNext { .. }
            | State::Finishing
            | State::Finished => Err(Error::Misuse),
        }
    }

    fn on_count(&mut self, count: u8) -> Result<Event, Error> {
        match self.operation {
            Operation::Identify if count == 0 => self.emit(Event::NoMatch, State::Finishing),
            Operation::Identify => self.send(Request::identify(), State::Identify),
            Operation::Enroll(_) if count >= SLOTS => Err(Error::StorageFull),
            Operation::Enroll(_) if count == 0 || !self.variant.can_list() => {
                self.next_touch(count)
            }
            // Deleting leaves gaps, so the count is not the next free slot.
            Operation::Enroll(_) => self.send(
                Request::slot_info(0, self.variant),
                State::FindSlot { slot: 0, count },
            ),
            Operation::List if count == 0 => self.emit(Event::Done, State::Finished),
            Operation::List => self.send(
                Request::slot_info(0, self.variant),
                State::ListSlot {
                    slot: 0,
                    count,
                    found: 0,
                },
            ),
            Operation::Delete { .. } if count == 0 => Err(Error::NotFound),
            Operation::Delete { slot, id } => {
                let slot = if self.variant.can_list() { slot } else { 0 };
                self.send(Request::delete(slot, &id), State::Delete { count })
            }
            Operation::Clear => Err(Error::Misuse),
        }
    }

    fn next_touch(&mut self, slot: u8) -> Result<Event, Error> {
        if self.stage < ENROLL_STAGES {
            self.send(
                Request::enroll_touch(slot, self.stage),
                State::Touch { slot },
            )
        } else {
            self.send(Request::check_duplicate(), State::Duplicate { slot })
        }
    }

    fn on_touch(&mut self, slot: u8, status: Status) -> Result<Event, Error> {
        if status == Status::Ok(0) {
            self.stage += 1;
            self.bad_touches = 0;
            return self.emit(Event::Stage(self.stage), State::NextTouch { slot });
        }
        let event = match status {
            // While enrolling this only means the touch did not fit the others.
            Status::NotEnrolled => Event::BadTouch(status),
            other => bad_touch(other)?,
        };
        self.bad_touches += 1;
        if self.bad_touches >= MAX_BAD_TOUCHES {
            return Err(Error::TooManyRetries);
        }
        self.emit(event, State::NextTouch { slot })
    }

    /// Reads the slot after `slot`, or ends the list.
    ///
    /// A short list must be an error: fprintd deletes saved prints that the
    /// device does not list. Extra entries are harmless.
    fn list_after(&mut self, slot: u8, count: u8, found: u8) -> Result<Event, Error> {
        let slot = slot + 1;
        if slot < SLOTS {
            self.send(
                Request::slot_info(slot, self.variant),
                State::ListSlot { slot, count, found },
            )
        } else if found < count {
            Err(Error::IncompleteList)
        } else {
            self.emit(Event::Done, State::Finished)
        }
    }

    fn slot_info(&self, reply: &[u8]) -> Result<SlotInfo, Error> {
        proto::slot_info(reply, self.variant).map_err(|_| Error::Protocol)
    }
}

fn status(reply: &[u8]) -> Result<Status, Error> {
    proto::status(reply).map_err(|_| Error::Protocol)
}

fn count(reply: &[u8]) -> Result<u8, Error> {
    match status(reply)? {
        Status::Ok(count) if count <= SLOTS => Ok(count),
        Status::Refused => Err(Error::Refused),
        _ => Err(Error::Protocol),
    }
}

/// Requires plain success from a command that returns no value.
fn accepted(status: Status) -> Result<(), Error> {
    match status {
        Status::Ok(0) => Ok(()),
        other => Err(failure(other)),
    }
}

fn bad_touch(status: Status) -> Result<Event, Error> {
    match status {
        Status::MoveDown
        | Status::MoveRight
        | Status::MoveUp
        | Status::MoveLeft
        | Status::SensorDirty
        | Status::NotEnoughSurface => Ok(Event::BadTouch(status)),
        other => Err(failure(other)),
    }
}

fn failure(status: Status) -> Error {
    match status {
        Status::StorageFull => Error::StorageFull,
        Status::NotEnrolled => Error::NotFound,
        Status::Refused => Error::Refused,
        Status::Ok(byte) | Status::Unknown(byte) => Error::Device(byte),
        Status::MoveDown => Error::Device(0x41),
        Status::MoveRight => Error::Device(0x42),
        Status::MoveUp => Error::Device(0x43),
        Status::MoveLeft => Error::Device(0x44),
        Status::SensorDirty => Error::Device(0xfb),
        Status::NotEnoughSurface => Error::Device(0xfe),
    }
}
