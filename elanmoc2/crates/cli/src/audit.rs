// SPDX-License-Identifier: LGPL-2.1-or-later
//! Guided attack test on real hardware: can a touch that belongs to no login
//! turn into one? Talks to the reader below the driver's own safeguards, to
//! see what the reader itself does.
//!
//! Only runs on an empty reader and removes what it stored.

use std::io;
use std::thread::sleep;
use std::time::{Duration, Instant};

use elanmoc2_core::proto::{SlotInfo, EP_FINGER, EP_OUT, MAX_REPLY};
use elanmoc2_core::{Event, Operation, Request, UserId};

use crate::selftest::{ready, touch};
use crate::Reader;

const A: &str = "A (RIGHT INDEX)";
const C: &str = "C (LEFT INDEX)";
const ROUNDS: usize = 3;

pub fn run(reader: &Reader) -> io::Result<bool> {
    let count = reader.count()?;
    if count != 0 {
        eprintln!("The reader holds {count} templates. This test needs an empty one.");
        return Ok(false);
    }
    println!("Two fingers are needed: {A} is the owner, {C} is the stranger.");
    println!("Nothing happens until you press Enter. Type q and Enter to stop.");
    let id = UserId::new(b"FP1-20260101-0-00000000-audit", reader.variant);
    println!("\n== 1. Store the owner's finger {A}");
    ready(&format!("Then touch 8 times with {A}, lifting it each time"))?;
    if reader.session(Operation::Enroll(id))?.last() != Some(&Event::Done) {
        return Ok(false);
    }
    let result = attacks(reader);
    println!("\n== Cleaning up");
    reader.stop_old_wait()?;
    println!("RESULT delete: {}", reader.run(Operation::Delete { slot: 0, id })?);
    println!("RESULT templates left: {}", reader.count()?);
    println!("Finished.");
    result
}

fn attacks(reader: &Reader) -> io::Result<bool> {
    let mut safe = true;

    println!("\n== 2. Does the reader forget the owner when a stranger fails?");
    touch(reader, A)?;
    println!("RESULT label after the owner: {:?}", reader.slot(0)?);
    touch(reader, C)?;
    let label = reader.slot(0)?;
    println!("RESULT label after the stranger: {label:?}");
    safe &= !matches!(label, SlotInfo::Used(_));

    println!("\n== 3. An enrollment crashes, and the next program cleans up first");
    for round in 1..=ROUNDS {
        reader.device.write(EP_OUT, Request::enroll_touch(1, 0).as_bytes(), 5_000)?;
        let _ = reader.device.read(EP_FINGER, MAX_REPLY, 500);
        reader.device.reset()?;
        reader.stop_old_wait()?;
        before_enter(C)?;
        let late = replies(reader, 300);
        println!("RESULT {round}/{ROUNDS} late reply: {late:02x?}");
        safe &= late.is_empty();
    }

    println!("\n== 4. The owner touches the sensor while no login is running");
    for round in 1..=ROUNDS {
        reader.stop_old_wait()?;
        before_enter(A)?;
        println!("Hands off the sensor now, for 4 seconds");
        sleep(Duration::from_secs(1));
        let start = Instant::now();
        reader.device.write(EP_OUT, Request::identify().as_bytes(), 5_000)?;
        let found = replies(reader, 2_500);
        println!(
            "RESULT {round}/{ROUNDS} login with nobody there: {found:02x?} after {:.1?}",
            start.elapsed()
        );
        safe &= !found.iter().any(|reply| reply.get(1).is_some_and(|&status| status < 0x10));
    }
    println!("RESULT no attack worked: {safe}");
    Ok(safe)
}

/// Has the user touch the sensor while no command is supposed to be waiting.
fn before_enter(finger: &str) -> io::Result<()> {
    ready(&format!("BEFORE pressing Enter, touch once with {finger} for a second and lift it"))
}

/// Reads until the endpoint is silent; the first reply may take `wait_ms`.
fn replies(reader: &Reader, wait_ms: u32) -> Vec<Vec<u8>> {
    let mut found = Vec::new();
    let mut wait = wait_ms;
    while let Ok(data) = reader.device.read(EP_FINGER, MAX_REPLY, wait) {
        found.push(data);
        wait = 200;
        if found.len() == 10 {
            break;
        }
    }
    found
}
