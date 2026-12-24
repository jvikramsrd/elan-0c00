// SPDX-License-Identifier: LGPL-2.1-or-later
//! Talks to the reader directly, without libfprint. For bring-up and debugging.

mod audit;
mod selftest;
mod usb;

use std::ffi::c_int;
use std::io::{self, ErrorKind};
use std::process::ExitCode;

use elanmoc2_core::proto::{self, SlotInfo, EP_FINGER, EP_OUT, EP_REPLY, SLOTS};
use elanmoc2_core::{Event, Operation, Request, Session, Status, UserId, Variant};
use usb::Device;

const USAGE: &str = "\
Usage: elanfp [-v] COMMAND

Reads only:
  probe          Firmware version, template count and every slot
  list           Stored templates
  identify       Match one touch

Changes the reader's storage:
  enroll ID      Store a finger under the label ID (8 touches)
  delete SLOT    Remove one template; on 04f3:0c00 give its ID instead
  selftest       Guided test with three fingers; needs an empty reader
  audit          Guided attack test with two fingers; needs an empty reader
  wipe --yes     Remove ALL templates, including other systems'

  -v             Print every USB transfer
Stop fprintd first: systemctl stop fprintd";

/// What a command line asks for.
type Action = Box<dyn Fn(&Reader) -> io::Result<bool>>;

struct Reader {
    device: Device,
    variant: Variant,
    verbose: bool,
}

impl Reader {
    fn open(verbose: bool) -> io::Result<Self> {
        let device = Device::open(|pid| Variant::from_product_id(pid).is_some())?;
        let variant = Variant::from_product_id(device.product_id).ok_or(ErrorKind::Unsupported)?;
        println!("Reader 04f3:{:04x} at {}", device.product_id, device.path.display());
        let reader = Self { device, variant, verbose };
        reader.stop_old_wait()?;
        Ok(reader)
    }

    /// Ends a finger wait that an earlier program left behind. A USB reset does
    /// not, and a touch could then answer the next command.
    fn stop_old_wait(&self) -> io::Result<()> {
        self.device.write(EP_OUT, Request::abort().as_bytes(), 1_000)?;
        while self.device.read(EP_REPLY, proto::MAX_REPLY, 50).is_ok() {}
        self.drain();
        Ok(())
    }

    /// Drops old finger replies so that they cannot answer the next command.
    fn drain(&self) {
        for _ in 0..8 {
            match self.device.read(EP_FINGER, proto::MAX_REPLY, 50) {
                Ok(data) => eprintln!("dropped an old reply: {data:02x?}"),
                Err(_) => break,
            }
        }
    }

    fn transfer(&self, request: &Request) -> io::Result<Vec<u8>> {
        if request.waits_for_finger() {
            self.drain();
        }
        if self.verbose {
            eprintln!("> {:02x?}", request.as_bytes());
        }
        self.device.write(EP_OUT, request.as_bytes(), 5_000)?;
        if request.reply_len == 0 {
            return Ok(Vec::new());
        }
        if request.waits_for_finger() {
            println!("Touch the sensor (Ctrl-C to stop)");
        }
        let reply =
            self.device.read(request.reply_ep, request.reply_len.into(), request.timeout_ms);
        if self.verbose {
            match &reply {
                Ok(data) => eprintln!("< {:02x}: {data:02x?}", request.reply_ep),
                Err(error) => eprintln!("< {:02x}: {error}", request.reply_ep),
            }
        }
        if reply.is_err() && request.waits_for_finger() {
            let abort = Request::abort();
            self.device.write(EP_OUT, abort.as_bytes(), 1_000)?;
            let answer = self.device.read(abort.reply_ep, abort.reply_len.into(), abort.timeout_ms);
            if self.verbose {
                eprintln!("abort: {answer:02x?}");
            }
            self.drain();
        }
        reply
    }

    /// Runs one operation, printing its events. Returns whether it worked.
    fn run(&self, operation: Operation) -> io::Result<bool> {
        Ok(self.session(operation)?.last() == Some(&Event::Done))
    }

    /// Like `run`, but returns all events other than transfers.
    fn session(&self, operation: Operation) -> io::Result<Vec<Event>> {
        let mut session = Session::new(operation, self.variant);
        let mut events = Vec::new();
        let mut reply = None;
        loop {
            let event = session.step(reply.take().as_deref());
            match event {
                Event::Transfer(request) => {
                    reply = Some(self.transfer(&request)?);
                    continue;
                }
                Event::BadTouch(status) => println!("Try again: {status:?}"),
                Event::Stage(stage) => println!("Touch {stage}/{} done", proto::ENROLL_STAGES),
                Event::Match { slot, id } => println!("Match: slot {slot}, {id:?}"),
                Event::NoMatch => println!("No match"),
                Event::Print { slot, id } => println!("Slot {slot}: {id:?}"),
                Event::Enrolled { slot: Some(slot), id } => {
                    println!("Stored in slot {slot} as {id:?}");
                }
                Event::Enrolled { slot: None, id } => println!("Stored as {id:?}"),
                Event::Done => {}
                Event::Failed(error) => eprintln!("Failed: {error:?}"),
            }
            events.push(event);
            if matches!(event, Event::Done | Event::Failed(_)) {
                return Ok(events);
            }
        }
    }

    fn count(&self) -> io::Result<u8> {
        let reply = self.transfer(&Request::enrolled_count())?;
        match proto::status(&reply) {
            Ok(Status::Ok(count)) => Ok(count),
            _ => Err(io::Error::other(format!("no template count: {reply:02x?}"))),
        }
    }

    fn slot(&self, slot: u8) -> io::Result<SlotInfo> {
        let reply = self.transfer(&Request::slot_info(slot, self.variant))?;
        proto::slot_info(&reply, self.variant)
            .map_err(|_| io::Error::other(format!("malformed slot info: {reply:02x?}")))
    }

    fn probe(&self) -> io::Result<bool> {
        println!("Firmware: {:02x?}", self.transfer(&Request::firmware_version())?);
        println!("Count:    {:02x?}", self.transfer(&Request::enrolled_count())?);
        if !self.variant.can_list() {
            println!("Last match: {:?} (this reader does not show its slots)", self.slot(0)?);
            return Ok(true);
        }
        for slot in 0..SLOTS {
            println!("Slot {slot}:   {:?}", self.slot(slot)?);
        }
        Ok(true)
    }

    fn delete(&self, what: &str) -> io::Result<bool> {
        if !self.variant.can_list() {
            let id = UserId::new(what.as_bytes(), self.variant);
            return self.run(Operation::Delete { slot: 0, id });
        }
        let Some(slot) = what.parse().ok().filter(|slot| *slot < SLOTS) else {
            eprintln!("SLOT must be 0 to {}", SLOTS - 1);
            return Ok(false);
        };
        match self.slot(slot)? {
            SlotInfo::Used(id) => self.run(Operation::Delete { slot, id }),
            other => {
                eprintln!("Slot {slot} cannot be deleted: {other:?}");
                Ok(false)
            }
        }
    }
}

/// Makes Ctrl-C interrupt a wait instead of ending the process, so that the
/// reader is told to stop waiting too.
fn catch_ctrl_c() {
    extern "C" {
        fn signal(signum: c_int, handler: extern "C" fn(c_int)) -> usize;
    }
    extern "C" fn ignore(_: c_int) {}
    const SIGINT: c_int = 2;
    // SAFETY: the handler does nothing, so it is async-signal-safe.
    unsafe { signal(SIGINT, ignore) };
}

fn main() -> ExitCode {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let verbose = args.first().is_some_and(|arg| arg == "-v");
    if verbose {
        args.remove(0);
    }
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let run: Action = match args[..] {
        ["probe"] => Box::new(Reader::probe),
        ["list"] => Box::new(|reader| reader.run(Operation::List)),
        ["identify"] => Box::new(|reader| reader.run(Operation::Identify)),
        ["enroll", id] if !id.is_empty() => {
            let id = id.to_owned();
            Box::new(move |reader| {
                reader.run(Operation::Enroll(UserId::new(id.as_bytes(), reader.variant)))
            })
        }
        ["delete", what] if !what.is_empty() => {
            let what = what.to_owned();
            Box::new(move |reader| reader.delete(&what))
        }
        ["selftest"] => Box::new(selftest::run),
        ["audit"] => Box::new(audit::run),
        ["wipe", "--yes"] => Box::new(|reader| reader.run(Operation::Clear)),
        _ => {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    };

    catch_ctrl_c();
    match Reader::open(verbose).and_then(|reader| run(&reader)) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(error) => {
            let hint = match error.kind() {
                ErrorKind::PermissionDenied => " (run with sudo)",
                ErrorKind::ResourceBusy => " (stop fprintd first)",
                _ => "",
            };
            eprintln!("elanfp: {error}{hint}");
            ExitCode::FAILURE
        }
    }
}
