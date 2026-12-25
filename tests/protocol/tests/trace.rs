// SPDX-License-Identifier: LGPL-2.1-or-later
//! Replays bytes recorded from real readers.
//!
//! `trace_0c4c.txt` holds the bulk payloads of tests/elanmoc2/custom.pcapng
//! from libfprint merge request 330, by Davide Depau (LGPL-2.1-or-later).
//!
//! `trace_0c00.txt` was recorded on a 04f3:0c00 with
//! firmware 2.83. One finger wait that was stopped without a touch is left out.

use elanfp_protocol::{proto, Event, Operation, Session, UserId, Variant};

struct Trace {
    variant: Variant,
    packets: Vec<(u8, Vec<u8>)>,
    at: usize,
}

impl Trace {
    fn load() -> Self {
        Self::parse(include_str!("trace_0c4c.txt"), Variant::Standard)
    }

    fn parse(text: &str, variant: Variant) -> Self {
        let packets = text
            .lines()
            .map(|line| {
                let (ep, data) = line.split_once('\t').unwrap();
                let bytes = (0..data.len())
                    .step_by(2)
                    .map(|i| u8::from_str_radix(&data[i..i + 2], 16).unwrap())
                    .collect();
                (u8::from_str_radix(ep, 16).unwrap(), bytes)
            })
            .collect();
        Self {
            variant,
            packets,
            at: 0,
        }
    }

    /// Sends one command, requiring every byte to match the recording.
    fn send(&mut self, request: &proto::Request) -> Vec<u8> {
        let (ep, sent) = &self.packets[self.at];
        assert_eq!(
            (*ep, &sent[..]),
            (proto::EP_OUT, request.as_bytes()),
            "packet {}",
            self.at
        );
        self.at += 1;
        if request.reply_len == 0 {
            return Vec::new();
        }
        let (ep, data) = &self.packets[self.at];
        assert_eq!(*ep, request.reply_ep, "packet {}", self.at);
        assert!(data.len() <= usize::from(request.reply_len));
        self.at += 1;
        data.clone()
    }

    fn count(&mut self) -> u8 {
        self.send(&proto::Request::enrolled_count())[1]
    }

    fn run(&mut self, operation: Operation) -> Vec<Event> {
        let mut session = Session::new(operation, self.variant);
        let mut events = Vec::new();
        let mut reply: Option<Vec<u8>> = None;
        loop {
            match session.step(reply.take().as_deref()) {
                Event::Transfer(request) => reply = Some(self.send(&request)),
                event => {
                    events.push(event);
                    if matches!(event, Event::Done | Event::Failed(_)) {
                        return events;
                    }
                }
            }
        }
    }
}

#[test]
fn matches_recorded_hardware() {
    let mut trace = Trace::load();
    let id = UserId::new(b"FP1-00000000-2-00000000-nobody", Variant::Standard);

    assert_eq!(trace.run(Operation::Clear), [Event::Done]);
    assert_eq!(trace.run(Operation::List), [Event::Done]);

    let enroll = trace.run(Operation::Enroll(id));
    let stages: Vec<_> = enroll
        .iter()
        .filter_map(|e| match e {
            Event::Stage(n) => Some(*n),
            _ => None,
        })
        .collect();
    assert_eq!(stages, [1, 2, 3, 4, 5, 6, 7, 8]);
    assert_eq!(
        enroll
            .iter()
            .filter(|e| matches!(e, Event::BadTouch(_)))
            .count(),
        4
    );
    assert_eq!(
        enroll[enroll.len() - 2..],
        [Event::Enrolled { slot: Some(0), id }, Event::Done]
    );

    assert_eq!(
        trace.run(Operation::Identify),
        [Event::Match { slot: 0, id }, Event::Done]
    );
    assert_eq!(
        trace.run(Operation::List),
        [Event::Print { slot: 0, id }, Event::Done]
    );
}

/// Every command in the recording is one the encoder can produce, and every
/// reply decodes.
#[test]
fn whole_recording_is_understood() {
    use proto::{Request, Status};
    let trace = Trace::load();
    let mut last = Vec::new();
    for (ep, data) in &trace.packets {
        if *ep != proto::EP_OUT {
            if last[2] == 0x12 {
                proto::slot_info(data, Variant::Standard).unwrap();
            } else {
                assert!(
                    !matches!(proto::status(data).unwrap(), Status::Unknown(_)),
                    "{data:02x?}"
                );
            }
            continue;
        }
        let label = |d: &[u8]| UserId::new(&d[4..66], Variant::Standard);
        let expected = match data[2] {
            0x01 => Request::enroll_touch(data[3], data[5]),
            0x02 => Request::abort(),
            0x03 => Request::identify(),
            0x04 => Request::enrolled_count(),
            0x10 => Request::check_duplicate(),
            0x11 => Request::commit((data[3] & 0xf) - 5, &label(data)),
            0x12 => Request::slot_info(data[3], Variant::Standard),
            0x13 => Request::delete((data[3] & 0xf) - 5, &label(data)),
            0x99 => Request::wipe(),
            other => panic!("unknown opcode {other:#x}"),
        };
        assert_eq!(data[..], *expected.as_bytes());
        last.clone_from(data);
    }
}

/// The recording also shows why the count is not the next free slot: after
/// slot 0 is deleted the count is 1 but slot 1 is the one still in use.
#[test]
fn recording_has_a_gap_after_delete() {
    let trace = Trace::load();
    let slots: Vec<_> = trace
        .packets
        .windows(2)
        .filter(|w| w[0].1.starts_with(&[0x40, 0xff, 0x12]))
        .map(|w| {
            (
                w[0].1[3],
                proto::slot_info(&w[1].1, Variant::Standard).unwrap(),
            )
        })
        .collect();
    let last_list = &slots[slots.len() - 10..];
    assert_eq!(last_list[0], (0, proto::SlotInfo::Empty));
    assert!(matches!(last_list[1], (1, proto::SlotInfo::Used(_))));
}

#[test]
fn matches_the_real_0c00() {
    use proto::Request;
    let variant = Variant::LastMatch;
    let mut trace = Trace::parse(include_str!("trace_0c00.txt"), variant);
    let label = |name: &str| {
        UserId::new(
            format!("FP1-20260101-0-00000000-{name}{}", name.repeat(80)).as_bytes(),
            variant,
        )
    };
    let (a, b, c) = (label("a"), label("b"), label("c"));
    let stored = |id| [Event::Enrolled { slot: None, id }, Event::Done];
    let matched = |slot, id| [Event::Match { slot, id }, Event::Done];

    assert_eq!(trace.count(), 0);
    let events = trace.run(Operation::Enroll(a));
    assert!(events.contains(&Event::BadTouch(proto::Status::MoveLeft)));
    assert!(events.ends_with(&stored(a)));
    assert_eq!((trace.count(), trace.count()), (1, 1));

    // The stored finger matches; four touches with two others do not.
    assert_eq!(trace.run(Operation::Identify), matched(0, a));
    for _ in 0..4 {
        assert_eq!(
            trace.run(Operation::Identify),
            [Event::NoMatch, Event::Done]
        );
    }

    // Every slot shows the finger that matched last.
    assert!(trace.run(Operation::Enroll(b)).ends_with(&stored(b)));
    assert_eq!(trace.count(), 2);
    for (slot, id) in [(1, b), (0, a)] {
        assert_eq!(trace.run(Operation::Identify), matched(slot, id));
        for slot in 0..proto::SLOTS {
            let reply = trace.send(&Request::slot_info(slot, variant));
            assert_eq!(
                proto::slot_info(&reply, variant).unwrap(),
                proto::SlotInfo::Used(id)
            );
        }
    }

    assert_eq!(
        trace.run(Operation::Delete { slot: 0, id: a }),
        [Event::Done]
    );
    assert_eq!(
        trace.run(Operation::Identify),
        [Event::NoMatch, Event::Done]
    );
    assert_eq!(trace.run(Operation::Identify), matched(1, b));

    // This asks for slot 1, which is in use. The chip takes slot 0 instead.
    assert!(trace.run(Operation::Enroll(c)).ends_with(&stored(c)));
    assert_eq!(trace.count(), 2);
    assert_eq!(trace.run(Operation::Identify), matched(1, b));
    assert_eq!(trace.run(Operation::Identify), matched(0, c));

    // Both deletes name slot 1, and yet both templates go.
    assert_eq!(trace.count(), 2);
    assert_eq!(trace.send(&Request::delete(1, &b)), [0x40, 0]);
    assert_eq!(trace.count(), 1);
    assert_eq!(trace.send(&Request::delete(1, &c)), [0x40, 0]);
    assert_eq!(trace.count(), 0);
    assert_eq!(trace.at, trace.packets.len());
}
