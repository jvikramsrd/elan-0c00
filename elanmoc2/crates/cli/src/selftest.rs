// SPDX-License-Identifier: LGPL-2.1-or-later
//! Guided test on real hardware: the right finger is accepted and others are
//! not, and storing and deleting leave the other fingers alone.
//!
//! Only runs on an empty reader and removes what it stored.

use std::io::{self, Write};
use std::time::Instant;

use elanmoc2_core::proto::{SlotInfo, SLOTS};
use elanmoc2_core::{Event, Operation, Request, UserId};

use crate::Reader;

const A: &str = "A (RIGHT INDEX)";
const B: &str = "B (RIGHT MIDDLE)";
const C: &str = "C (LEFT INDEX)";

type Stored = Vec<UserId>;

pub fn run(reader: &Reader) -> io::Result<bool> {
    let count = reader.count()?;
    if count != 0 {
        eprintln!("The reader holds {count} templates. This test needs an empty one.");
        return Ok(false);
    }
    println!("Three fingers are needed: {A}, {B} and {C}.");
    println!("Nothing happens until you press Enter. Type q and Enter to stop.");

    let mut stored = Stored::new();
    let result = steps(reader, &mut stored);
    println!("\n== Cleaning up");
    for id in stored {
        println!("RESULT delete {id:?}: {}", reader.run(Operation::Delete { slot: 0, id })?);
    }
    println!("RESULT templates left: {}", reader.count()?);
    println!("Finished.");
    result
}

fn steps(reader: &Reader, stored: &mut Stored) -> io::Result<bool> {
    // As long as the reader can store, to see whether all of it comes back.
    let label = |name: &str| {
        let text = format!("FP1-20260101-0-00000000-{name}{}", name.repeat(80));
        UserId::new(text.as_bytes(), reader.variant)
    };

    println!("\n== 1. Store finger {A}");
    ready(&format!("Then touch 8 times with {A}, lifting it each time"))?;
    if !enroll(reader, label("a"), stored)? {
        return Ok(false);
    }

    println!("\n== 2. Nothing on the sensor");
    ready("Keep ALL fingers off the sensor for 3 seconds after Enter")?;
    let mut wait = Request::identify();
    wait.timeout_ms = 3_000;
    println!("RESULT untouched: {:?}", reader.transfer(&wait).map_err(|error| error.kind()));
    println!("RESULT count after stopping: {}", reader.count()?);

    println!("\n== 3. Is the right finger accepted, and are others rejected?");
    touch(reader, A)?;
    let mut rejected = true;
    for finger in [B, C, B, C] {
        rejected &= touch(reader, finger)? == Event::NoMatch;
    }
    println!("RESULT all other fingers rejected: {rejected}");
    if !rejected {
        return Ok(false);
    }

    println!("\n== 4. Store finger {B}");
    ready(&format!("Then touch 8 times with {B}, lifting it each time"))?;
    if !enroll(reader, label("b"), stored)? {
        return Ok(false);
    }
    touch(reader, B)?;
    labels(reader)?;
    touch(reader, A)?;
    labels(reader)?;

    println!("\n== 5. Delete finger A, which leaves a gap");
    delete(reader, label("a"), stored)?;
    touch(reader, A)?;
    touch(reader, B)?;

    println!("\n== 6. Store finger {C} in the gap");
    ready(&format!("Then touch 8 times with {C}, lifting it each time"))?;
    if !enroll(reader, label("c"), stored)? {
        return Ok(false);
    }
    touch(reader, B)?;
    touch(reader, C)?;

    println!("\n== 7. Delete finger B; C must stay");
    delete(reader, label("b"), stored)?;
    touch(reader, B)?;
    touch(reader, C)?;
    Ok(true)
}

/// The slot is always 0 here, as in the libfprint driver.
fn delete(reader: &Reader, id: UserId, stored: &mut Stored) -> io::Result<()> {
    let deleted = reader.run(Operation::Delete { slot: 0, id })?;
    println!("RESULT delete {id:?}: {deleted}, count {}", reader.count()?);
    if deleted {
        stored.retain(|other| *other != id);
    }
    Ok(())
}

/// Waits for Enter, so that a finger left from the last step does not count.
pub fn ready(instruction: &str) -> io::Result<()> {
    println!("LIFT your finger. {instruction}.");
    print!("Press Enter first: ");
    io::stdout().flush()?;
    let mut line = String::new();
    if io::stdin().read_line(&mut line)? == 0 || line.trim() == "q" {
        return Err(io::Error::other("stopped"));
    }
    Ok(())
}

/// Identifies one good touch.
pub fn touch(reader: &Reader, finger: &str) -> io::Result<Event> {
    ready(&format!("Then touch once with {finger}"))?;
    loop {
        let start = Instant::now();
        let events = reader.session(Operation::Identify)?;
        if !matches!(events[0], Event::BadTouch(_)) {
            println!("RESULT {finger}: {:?} after {:.1?}", events[0], start.elapsed());
            return Ok(events[0]);
        }
    }
}

fn enroll(reader: &Reader, id: UserId, stored: &mut Stored) -> io::Result<bool> {
    let events = reader.session(Operation::Enroll(id))?;
    let done = events.iter().any(|event| matches!(event, Event::Enrolled { .. }));
    if done {
        stored.push(id);
    }
    println!("RESULT stored: {done}, count {}", reader.count()?);
    Ok(done)
}

fn labels(reader: &Reader) -> io::Result<()> {
    let slots: Vec<SlotInfo> =
        (0..SLOTS).map(|slot| reader.slot(slot)).collect::<Result<_, _>>()?;
    let same = slots.iter().all(|info| *info == slots[0]);
    println!("RESULT labels all the same: {same}; slot 0: {:?}; slot 1: {:?}", slots[0], slots[1]);
    Ok(())
}
