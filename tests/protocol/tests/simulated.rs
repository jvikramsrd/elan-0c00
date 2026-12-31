// SPDX-License-Identifier: LGPL-2.1-or-later
//! Fault cases, against a simulated chip. These check the driver's logic;
//! they are not evidence of how the hardware behaves.

use elanfp_protocol::proto::{Request, Status, SLOTS};
use elanfp_protocol::{Error, Event, Operation, Session, UserId, Variant};

#[derive(Default)]
struct Chip {
    slots: [Option<Vec<u8>>; SLOTS as usize],
    /// Labels that stay readable although the template is gone.
    stale: [Option<Vec<u8>>; SLOTS as usize],
    /// Status bytes for the next touches; success when empty.
    touches: Vec<u8>,
    hides_info: bool,
    empty_replies: u8,
    duplicate: bool,
    delete_status: u8,
    /// Says yes to a delete without doing it.
    ignores_delete: bool,
    log: Vec<Vec<u8>>,
}

impl Chip {
    fn with(slots: &[u8]) -> Self {
        let mut chip = Self::default();
        for &slot in slots {
            chip.slots[usize::from(slot)] = Some(label(slot).as_bytes().to_vec());
        }
        chip
    }

    fn reply(&mut self, request: &Request) -> Vec<u8> {
        let out = request.as_bytes().to_vec();
        self.log.push(out.clone());
        if request.reply_len > 0 && self.empty_replies > 0 {
            self.empty_replies -= 1;
            return Vec::new();
        }
        let mut touch = |ok| {
            if self.touches.is_empty() {
                ok
            } else {
                self.touches.remove(0)
            }
        };
        match out[2] {
            0x01 => vec![0x40, touch(0)],
            0x03 => vec![0x40, touch(0xfd)],
            0x04 => vec![0x40, self.slots.iter().flatten().count() as u8],
            0x10 => vec![0x40, u8::from(self.duplicate), 0xff],
            0x11 => {
                let slot = usize::from((out[3] & 0xf) - 5);
                assert!(self.slots[slot].is_none(), "overwrote slot {slot}");
                self.slots[slot] = Some(out[4..].to_vec());
                vec![0x40, 0]
            }
            0x12 if self.hides_info => vec![0x40, 0xff],
            0x12 => {
                let slot = usize::from(out[3]);
                let mut data = vec![0x40, 0];
                data.extend(
                    self.slots[slot]
                        .iter()
                        .chain(&self.stale[slot])
                        .next()
                        .into_iter()
                        .flatten(),
                );
                data.resize(64, 0);
                data
            }
            0x13 => {
                if self.delete_status == 0 && !self.ignores_delete {
                    self.slots[usize::from((out[3] & 0xf) - 5)] = None;
                }
                vec![0x40, self.delete_status]
            }
            0x99 => {
                self.slots = Default::default();
                Vec::new()
            }
            other => panic!("unexpected opcode {other:#x}"),
        }
    }

    fn run(&mut self, operation: Operation) -> Vec<Event> {
        let mut session = Session::new(operation, Variant::Standard);
        let (mut events, mut reply) = (Vec::new(), None::<Vec<u8>>);
        for _ in 0..1000 {
            match session.step(reply.take().as_deref()) {
                Event::Transfer(request) => reply = Some(self.reply(&request)),
                event => {
                    events.push(event);
                    if matches!(event, Event::Done | Event::Failed(_)) {
                        return events;
                    }
                }
            }
        }
        panic!("session does not end");
    }

    fn sent(&self, opcode: u8) -> usize {
        self.log.iter().filter(|out| out[2] == opcode).count()
    }
}

fn label(slot: u8) -> UserId {
    UserId::new(
        format!("FP1-20260101-{slot}-00000000-user").as_bytes(),
        Variant::Standard,
    )
}

fn new_id() -> UserId {
    UserId::new(b"FP1-20260102-7-12345678-new", Variant::Standard)
}

#[test]
fn enroll_fills_the_gap_and_never_overwrites() {
    let mut chip = Chip::with(&[1]);
    let events = chip.run(Operation::Enroll(new_id()));
    assert_eq!(
        events[events.len() - 2..],
        [
            Event::Enrolled {
                slot: Some(0),
                id: new_id()
            },
            Event::Done
        ]
    );
    let mut chip = Chip::with(&[0, 1, 3]);
    assert!(chip
        .run(Operation::Enroll(new_id()))
        .contains(&Event::Enrolled {
            slot: Some(2),
            id: new_id()
        }));
}

#[test]
fn enroll_falls_back_to_count_when_info_is_hidden_or_stale() {
    let mut chip = Chip::with(&[0, 1]);
    chip.hides_info = true;
    assert!(chip
        .run(Operation::Enroll(new_id()))
        .contains(&Event::Enrolled {
            slot: Some(2),
            id: new_id()
        }));
    let mut chip = Chip::with(&[0]);
    chip.stale = std::array::from_fn(|_| Some(b"old".to_vec()));
    assert!(chip
        .run(Operation::Enroll(new_id()))
        .contains(&Event::Enrolled {
            slot: Some(1),
            id: new_id()
        }));
}

#[test]
fn enroll_stops_when_full_or_duplicate_without_changing_storage() {
    let mut chip = Chip::with(&[0, 1, 2, 3, 4, 5, 6, 7, 8, 9]);
    assert_eq!(
        chip.run(Operation::Enroll(new_id())),
        [Event::Failed(Error::StorageFull)]
    );
    let mut chip = Chip::with(&[0]);
    chip.duplicate = true;
    assert_eq!(
        chip.run(Operation::Enroll(new_id())).last(),
        Some(&Event::Failed(Error::Duplicate))
    );
    assert_eq!(
        (chip.sent(0x11), chip.sent(0x13), chip.sent(0x99)),
        (0, 0, 0)
    );
}

#[test]
fn enroll_gives_up_on_endless_rejection() {
    let mut chip = Chip {
        touches: vec![0xfe; 100],
        ..Default::default()
    };
    assert_eq!(
        chip.run(Operation::Enroll(new_id())).last(),
        Some(&Event::Failed(Error::TooManyRetries))
    );
    assert_eq!(chip.sent(0x11), 0);
}

#[test]
fn identify_outcomes() {
    let run = |touch| {
        let mut chip = Chip::with(&[4]);
        chip.touches = vec![touch];
        chip.run(Operation::Identify)
    };
    assert_eq!(
        run(4),
        [
            Event::Match {
                slot: 4,
                id: label(4)
            },
            Event::Done
        ]
    );
    assert_eq!(run(0xfd), [Event::NoMatch, Event::Done]);
    assert_eq!(
        run(0xfb),
        [Event::BadTouch(Status::SensorDirty), Event::Done]
    );
    assert_eq!(run(0x99), [Event::Failed(Error::Device(0x99))]);
    // A slot number past the end must not be used.
    assert_eq!(run(0x0c), [Event::Failed(Error::Protocol)]);
    // A matched slot without a label is not a match for anyone.
    assert_eq!(run(5), [Event::NoMatch, Event::Done]);
    // Nothing enrolled: answer without asking for a finger.
    let mut chip = Chip::default();
    assert_eq!(chip.run(Operation::Identify), [Event::NoMatch, Event::Done]);
    assert_eq!(chip.sent(0x03), 0);
}

#[test]
fn identify_does_not_match_when_the_label_is_refused() {
    let mut chip = Chip::with(&[0]);
    chip.touches = vec![0];
    chip.hides_info = true;
    assert_eq!(
        chip.run(Operation::Identify),
        [Event::Failed(Error::Refused)]
    );
}

/// fprintd deletes saved prints that are missing from the list.
#[test]
fn list_is_complete_or_an_error() {
    let mut chip = Chip::with(&[1, 9]);
    assert_eq!(
        chip.run(Operation::List),
        [
            Event::Print {
                slot: 1,
                id: label(1)
            },
            Event::Print {
                slot: 9,
                id: label(9)
            },
            Event::Done
        ]
    );
    chip.hides_info = true;
    assert_eq!(chip.run(Operation::List), [Event::Failed(Error::Refused)]);
    let mut chip = Chip::with(&[1]);
    chip.slots[3] = Some(Vec::new()); // counted, but reads as empty
    assert_eq!(
        chip.run(Operation::List).last(),
        Some(&Event::Failed(Error::IncompleteList))
    );
    // A leftover label must not hide the real print behind it.
    let mut chip = Chip::with(&[6]);
    chip.stale[0] = Some(b"old".to_vec());
    assert!(chip.run(Operation::List).contains(&Event::Print {
        slot: 6,
        id: label(6)
    }));
}

#[test]
fn delete_never_wipes_and_reports_failure() {
    let delete = Operation::Delete {
        slot: 2,
        id: label(2),
    };
    let mut chip = Chip::with(&[2, 3]);
    assert_eq!(chip.run(delete), [Event::Done]);
    assert_eq!(chip.slots.iter().flatten().count(), 1);
    let mut chip = Chip::with(&[2]);
    chip.delete_status = 0x55;
    assert_eq!(chip.run(delete), [Event::Failed(Error::Device(0x55))]);
    let mut ignoring = Chip::with(&[2]);
    ignoring.ignores_delete = true;
    assert_eq!(ignoring.run(delete), [Event::Failed(Error::NotDeleted)]);
    assert_eq!(chip.sent(0x99), 0);
    assert_eq!(
        Chip::default().run(delete),
        [Event::Failed(Error::NotFound)]
    );
    let bad = Operation::Delete {
        slot: 200,
        id: label(2),
    };
    assert_eq!(chip.run(bad), [Event::Failed(Error::NotFound)]);
}

#[test]
fn empty_replies_are_retried_a_few_times() {
    let mut chip = Chip::with(&[1]);
    chip.empty_replies = 3;
    assert_eq!(chip.run(Operation::List).last(), Some(&Event::Done));
    chip.empty_replies = 4;
    assert_eq!(chip.run(Operation::List), [Event::Failed(Error::NoReply)]);
}

/// Whatever the reader replies, a session ends cleanly, and it only reports a
/// match if this very session asked for a finger, was told a valid slot, and
/// then read a label.
#[test]
fn garbage_never_panics_or_matches() {
    let mut seed = 0x9e37_79b9_u32;
    let mut random = move || {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        seed
    };
    let mut matches = 0;
    for round in 0..200_000 {
        let operation = match round % 5 {
            0 => Operation::Identify,
            1 => Operation::Enroll(new_id()),
            2 => Operation::List,
            3 => Operation::Delete {
                slot: random() as u8,
                id: new_id(),
            },
            _ => Operation::Clear,
        };
        let variant = [Variant::LastMatch, Variant::Standard][random() as usize % 2];
        let mut session = Session::new(operation, variant);
        let mut reply: Option<Vec<u8>> = None;
        let mut exchanges: Vec<(Request, Vec<u8>)> = Vec::new();
        for _ in 0..400 {
            match session.step(reply.take().as_deref()) {
                Event::Match { slot, id } => {
                    assert_eq!(operation, Operation::Identify);
                    let [.., (asked, slot_reply), (info, label)] = &exchanges[..] else {
                        panic!("a match out of nowhere");
                    };
                    assert_eq!(*asked, Request::identify());
                    assert_eq!(slot_reply[..], [0x40, slot]);
                    assert!(slot < SLOTS);
                    assert_eq!(*info, Request::slot_info(slot, variant));
                    assert!(!id.is_empty() && label[0] == 0x40 && label[1] < 0x10);
                    matches += 1;
                }
                Event::Transfer(request) => {
                    assert!(request.as_bytes().len() <= 72);
                    let len =
                        [0, 1, 2, 3, 64, 70, usize::from(request.reply_len)][random() as usize % 7];
                    let mut data: Vec<u8> = (0..len).map(|_| random() as u8).collect();
                    if let Some(first) = data.first_mut().filter(|_| random() % 8 != 0) {
                        *first = 0x40;
                    }
                    if let Some(status) = data.get_mut(1).filter(|_| random() % 2 == 0) {
                        *status &= 0x0f;
                    }
                    // An empty reply to a query only makes the session ask again.
                    if !data.is_empty() {
                        exchanges.push((request, data.clone()));
                    }
                    reply = Some(data);
                }
                Event::Done | Event::Failed(_) => break,
                _ => {}
            }
        }
    }
    assert!(matches > 20, "too few matches to mean anything: {matches}");
}

#[test]
fn ids_survive_a_round_trip() {
    let long = [b'x'; 200];
    for variant in [Variant::LastMatch, Variant::Standard] {
        let id = UserId::new(&long, variant);
        assert_eq!(id.as_bytes().len(), variant.max_user_id());
        assert_eq!(UserId::new(id.as_bytes(), variant), id);
    }
}

#[test]
fn steps_out_of_order_are_rejected() {
    let mut session = Session::new(Operation::List, Variant::Standard);
    assert_eq!(session.step(Some(&[0x40, 0])), Event::Failed(Error::Misuse));
    assert_eq!(session.step(None), Event::Failed(Error::Misuse));
}

/// Replies recorded from a real 04f3:0c00 with one finger stored: every slot
/// "holds" the finger that matched last.
#[test]
fn last_match_reader_never_lists() {
    let mut session = Session::new(Operation::List, Variant::LastMatch);
    assert_eq!(session.step(None), Event::Failed(Error::Unsupported));

    let id = UserId::new(b"FP1-20260101-0-00000000-A", Variant::LastMatch);
    let mut session = Session::new(Operation::Identify, Variant::LastMatch);
    assert_eq!(
        session.step(None),
        Event::Transfer(Request::enrolled_count())
    );
    assert_eq!(
        session.step(Some(&[0x40, 1])),
        Event::Transfer(Request::identify())
    );
    let info = Request::slot_info(0, Variant::LastMatch);
    assert_eq!(info.reply_len, 70);
    assert_eq!(session.step(Some(&[0x40, 0])), Event::Transfer(info));
    let mut reply = [0; 70];
    reply[0] = 0x40;
    reply[2..2 + id.as_bytes().len()].copy_from_slice(id.as_bytes());
    assert_eq!(session.step(Some(&reply)), Event::Match { slot: 0, id });
}

#[test]
fn last_match_delete_ignores_slot() {
    let id = UserId::new(b"FP1-20260101-0-00000000-A", Variant::LastMatch);
    let mut session = Session::new(Operation::Delete { slot: 200, id }, Variant::LastMatch);
    assert_eq!(
        session.step(None),
        Event::Transfer(Request::enrolled_count())
    );
    let expected = Request::delete(0, &id);
    assert_eq!(expected.as_bytes()[3], 0xf5);
    assert_eq!(session.step(Some(&[0x40, 1])), Event::Transfer(expected));
    assert_eq!(
        session.step(Some(&[0x40, 0])),
        Event::Transfer(Request::enrolled_count())
    );
    assert_eq!(session.step(Some(&[0x40, 0])), Event::Done);

    let mut standard = Session::new(Operation::Delete { slot: 200, id }, Variant::Standard);
    assert_eq!(standard.step(None), Event::Failed(Error::NotFound));
}

#[test]
fn all_ff_full_length_id_is_rejected_and_short_ff_survives() {
    assert!(UserId::new(&[0xff; 68], Variant::LastMatch).is_empty());
    assert!(UserId::new(&[0xff; 62], Variant::Standard).is_empty());

    let short = UserId::new(&[0xff; 3], Variant::Standard);
    assert!(!short.is_empty());
    let mut reply = [0u8; 64];
    reply[0] = 0x40;
    reply[2..5].copy_from_slice(short.as_bytes());
    assert_eq!(
        elanfp_protocol::proto::slot_info(&reply, Variant::Standard),
        Ok(elanfp_protocol::proto::SlotInfo::Used(short))
    );
}

#[test]
fn request_with_id_clamps_out_of_range_slot() {
    let id = new_id();
    assert_eq!(Request::commit(255, &id).as_bytes()[3], 0xfe);
    assert_eq!(Request::delete(255, &id).as_bytes()[3], 0xfe);
}

#[test]
fn cannot_cancel_once_the_reader_changes_something() {
    let id = new_id();
    let mut session = Session::new(Operation::Enroll(id), Variant::LastMatch);
    let mut event = session.step(None);
    let mut committed = false;
    loop {
        let reply: Option<&[u8]> = match event {
            Event::Transfer(request) => {
                committed |= request == Request::commit(0, &id);
                Some(match request {
                    r if r == Request::check_duplicate() => &[0x40, 0, 0xff],
                    _ => &[0x40, 0],
                })
            }
            Event::Done => break,
            Event::Failed(error) => panic!("{error:?}"),
            _ => None,
        };
        assert_eq!(session.can_cancel(), !committed, "{event:?}");
        event = session.step(reply);
    }
    assert!(committed);

    for operation in [Operation::Clear, Operation::Delete { slot: 0, id }] {
        let mut session = Session::new(operation, Variant::LastMatch);
        assert!(session.can_cancel());
        let mut event = session.step(None);
        if operation != Operation::Clear {
            assert!(session.can_cancel());
            event = session.step(Some(&[0x40, 1]));
        }
        assert!(matches!(event, Event::Transfer(_)));
        assert!(!session.can_cancel());
    }
}
