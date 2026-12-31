// SPDX-License-Identifier: LGPL-2.1+
//! Kernel driver for ELAN match-on-chip fingerprint readers (04f3:0c00 family).
//!
//! The driver owns the reader and runs whole operations on it. `/dev/elanfp`
//! only takes "identify", "enroll" and so on, see `elanfp.h`; no program can
//! send the reader a command of its own, or leave it waiting for a finger.
//!
//! The reader's own language is in `proto.rs` and `session.rs`. They do no
//! input or output and have no `unsafe`, so that they can be tested alone.

use core::ptr::NonNull;
use kernel::{
    bindings,
    device::{
        self,
        Core, //
    },
    driver,
    fs::File,
    ioctl::{
        _IO,
        _IOR,
        _IOW, //
    },
    miscdevice::{
        MiscDevice,
        MiscDeviceOptions,
        MiscDeviceRegistration, //
    },
    new_mutex,
    prelude::*,
    sync::{
        atomic::{
            Atomic,
            Full,
            Relaxed,
            Release, //
        },
        Arc,
        ArcBorrow,
        Mutex, //
    },
    time::{
        Instant,
        Monotonic, //
    },
    transmute::{
        AsBytes,
        FromBytes, //
    },
    uaccess::{
        UserPtr,
        UserSlice, //
    },
    usb, //
};

#[allow(unreachable_pub)]
mod code;
#[allow(dead_code, unreachable_pub)]
mod proto;
#[allow(dead_code, unreachable_pub)]
mod session;

use proto::{
    Request,
    UserId,
    Variant,
    ENROLL_STAGES,
    EP_FINGER,
    EP_OUT,
    EP_REPLY, //
};
use session::{
    Event,
    Operation,
    Session, //
};

const VENDOR: u16 = 0x04f3;
/// Any reply, rounded up to whole packets.
const BUFFER_SIZE: usize = 128;
const SEND_TIMEOUT_MS: c_int = 5_000;
/// How often a finger wait looks for a signal, a cancel or an unplug.
const FINGER_POLL_MS: c_int = 100;
/// How often a reply wait looks for a cancel or an unplug.
const REPLY_POLL_MS: c_int = 500;
const CLEAR_TIMEOUT_MS: c_int = 50;
const CLEAR_MAX_READS: usize = 8;
/// A timeout this late says that the computer was busy, not that the reader
/// had nothing to say.
const CLEAR_LATE_MS: i64 = 50;

// The interface to user space. Keep in step with `elanfp.h`.

const ABI_VERSION: u32 = 1;
const MAX_ID: usize = 128;
/// The reader now waits for a finger. The other kinds are in `code.rs`.
const EVENT_TOUCH: u32 = 0;
const FLAG_CAN_LIST: u32 = 1;

#[repr(C)]
struct Info {
    abi: u32,
    vendor: u16,
    product: u16,
    enroll_stages: u32,
    flags: u32,
}

#[repr(C)]
struct Start {
    operation: u32,
    slot: u32,
    id_len: u32,
    id: [u8; MAX_ID],
}

#[repr(C)]
struct RawEvent {
    kind: u32,
    value: u32,
    id_len: u32,
    id: [u8; MAX_ID],
}

// SAFETY: These structs have no padding, which would leak kernel memory.
unsafe impl AsBytes for Info {}
// SAFETY: These structs have no padding, which would leak kernel memory.
unsafe impl AsBytes for RawEvent {}
// SAFETY: Every bit pattern is a valid `Start`.
unsafe impl FromBytes for Start {}

const _: () = {
    assert!(size_of::<Info>() == 16);
    assert!(size_of::<Start>() == 12 + MAX_ID);
    assert!(size_of::<RawEvent>() == 12 + MAX_ID);
    assert!(proto::MAX_REPLY <= MAX_ID);
};

const IOCTL: u32 = 0xE7;
const IOC_INFO: u32 = _IOR::<Info>(IOCTL, 0);
const IOC_START: u32 = _IOW::<Start>(IOCTL, 1);
const IOC_NEXT: u32 = _IOR::<RawEvent>(IOCTL, 2);
const IOC_CANCEL: u32 = _IO(IOCTL, 3);

/// A counted reference to the USB device.
///
/// # Invariants
///
/// `self.0` points to a valid `struct usb_device` for which this wrapper owns
/// one reference count acquired via `usb_get_dev` and released on `Drop` via
/// `usb_put_dev`.
struct UsbDevice(NonNull<bindings::usb_device>);

// SAFETY: A `struct usb_device` is reference-counted and usable from any thread.
unsafe impl Send for UsbDevice {}
// SAFETY: The USB core does its own locking.
unsafe impl Sync for UsbDevice {}

impl UsbDevice {
    /// Takes the device if it has the endpoints this driver uses.
    fn from_interface(interface: &usb::Interface<Core<'_>>) -> Result<Self> {
        // `Interface` is a transparent wrapper of `struct usb_interface`.
        let raw = core::ptr::from_ref(interface)
            .cast::<bindings::usb_interface>()
            .cast_mut();
        let endpoints = [EP_OUT, EP_REPLY, EP_FINGER, 0];
        // SAFETY: The interface is bound to us during probe, and the list of
        // endpoints ends in 0.
        if !unsafe { bindings::usb_check_bulk_endpoints(raw, endpoints.as_ptr()) } {
            return Err(ENODEV);
        }
        // SAFETY: The parent of a bound interface is a valid device.
        let device = unsafe { bindings::usb_get_dev(bindings::interface_to_usbdev(raw)) };
        NonNull::new(device).map(Self).ok_or(ENODEV)
    }

    /// Whether a user can unplug the reader, or anything that it hangs on.
    ///
    /// Readers are built in. One that is plugged in from outside may be a fake
    /// that says "match" to everything. The computer's firmware marks the ports
    /// that can be reached from outside. This looks at every step up to the
    /// root, as a hub can lie about its own ports, and a Thunderbolt dock brings
    /// a USB controller of its own.
    fn is_external(&self) -> bool {
        // SAFETY: We hold a reference to the device.
        let mut device: *const bindings::device = unsafe { &raw const (*self.0.as_ptr()).dev };
        while !device.is_null() {
            // SAFETY: A registered device holds a reference to its parent, and
            // so do the parents in turn.
            let (removable, parent) = unsafe { ((*device).removable, (*device).parent) };
            if removable == bindings::device_removable_DEVICE_REMOVABLE {
                return true;
            }
            device = parent;
        }
        false
    }

    /// Runs one bulk transfer. Returns its result and the number of bytes moved,
    /// which can be above zero even if it failed.
    ///
    /// The caller makes sure that the interface is still bound, see `Reader`.
    /// Signals do not cut a transfer short, as a killed program still has to
    /// stop the reader. All timeouts are short except the one after a wipe.
    fn bulk(&self, endpoint: u8, data: &mut [u8], timeout_ms: c_int) -> (Result, usize) {
        const PIPE_BULK: u32 = 3;
        const DIRECTION_IN: u8 = 0x80;

        // SAFETY: We hold a reference to the device; its number does not change
        // while an interface is bound.
        let number = unsafe { (*self.0.as_ptr()).devnum } as u32;
        let pipe = PIPE_BULK << 30
            | u32::from(endpoint & 0x0f) << 15
            | number << 8
            | u32::from(endpoint & DIRECTION_IN);
        let mut moved: c_int = 0;
        // SAFETY: The device is valid, and `data` is heap memory that lives
        // until the call returns, by when the transfer is over.
        let result = unsafe {
            bindings::usb_bulk_msg(
                self.0.as_ptr(),
                pipe,
                data.as_mut_ptr().cast(),
                data.len() as c_int,
                &mut moved,
                timeout_ms,
            )
        };
        let moved = usize::try_from(moved).unwrap_or(0).min(data.len());
        let result = kernel::error::to_result(result).map_err(|error| {
            // The USB core is already taking the interface away.
            if error == ESHUTDOWN {
                ENODEV
            } else {
                error
            }
        });
        (result, moved)
    }
}

impl Drop for UsbDevice {
    fn drop(&mut self) {
        // SAFETY: This gives back the reference taken in `from_interface`.
        unsafe { bindings::usb_put_dev(self.0.as_ptr()) };
    }
}

/// The transfers and the running operation, used by one thread at a time.
struct State {
    /// On the heap, as USB needs memory that it can do DMA to.
    buffer: KBox<[u8; BUFFER_SIZE]>,
    session: Option<Session>,
    /// The reader has been told to wait for a finger.
    waiting: bool,
}

#[pin_data]
struct Reader {
    device: UsbDevice,
    product: u16,
    variant: Variant,
    /// Only one program can use the reader at a time.
    in_use: Atomic<bool>,
    cancelled: Atomic<bool>,
    /// The interface is going away. Transfers happen under the lock of `state`
    /// after a look at this, so once it is set and the lock was free, no more
    /// can start.
    gone: Atomic<bool>,
    #[pin]
    state: Mutex<State>,
}

impl Reader {
    fn new(device: UsbDevice, product: u16) -> Result<Arc<Self>> {
        let variant = Variant::from_product_id(product).ok_or(ENODEV)?;
        let buffer = KBox::new([0; BUFFER_SIZE], GFP_KERNEL)?;
        Arc::pin_init(
            pin_init!(Self {
                device,
                product,
                variant,
                in_use: Atomic::new(false),
                cancelled: Atomic::new(false),
                gone: Atomic::new(false),
                state <- new_mutex!(State { buffer, session: None, waiting: false }),
            }),
            GFP_KERNEL,
        )
    }

    /// Ends all use of the USB device. Returns once no transfer is running.
    fn retire(&self) {
        self.gone.store(true, Relaxed);
        let mut state = self.state.lock();
        state.session = None;
        state.waiting = false;
    }

    fn send(&self, state: &mut State, request: &Request) -> Result {
        let command = request.as_bytes();
        let buffer = state.buffer.get_mut(..command.len()).ok_or(EINVAL)?;
        buffer.copy_from_slice(command);
        if self.gone.load(Relaxed) {
            return Err(ENODEV);
        }
        let (result, sent) = self.device.bulk(EP_OUT, buffer, SEND_TIMEOUT_MS);
        result?;
        if sent == command.len() {
            Ok(())
        } else {
            Err(EIO)
        }
    }

    fn receive(
        &self,
        state: &mut State,
        endpoint: u8,
        len: usize,
        timeout_ms: c_int,
    ) -> (Result, usize) {
        if self.gone.load(Relaxed) {
            return (Err(ENODEV), 0);
        }
        match state.buffer.get_mut(..len) {
            Some(buffer) => self.device.bulk(endpoint, buffer, timeout_ms),
            None => (Err(EINVAL), 0),
        }
    }

    /// Drops replies that are left over from earlier commands.
    ///
    /// A reply says nothing about which command it answers. An old one would
    /// pass as the answer to the next identify: on 04f3:0c00 an accepted
    /// enroll touch even reads as a match of the last person who unlocked. So
    /// nothing may be waiting on an endpoint when a command that matters is
    /// sent. If that cannot be made sure, the operation must fail.
    fn clear(&self, state: &mut State, endpoint: u8) -> Result {
        for _ in 0..CLEAR_MAX_READS {
            let begin = Instant::<Monotonic>::now();
            let (result, received) = self.receive(state, endpoint, BUFFER_SIZE, CLEAR_TIMEOUT_MS);
            let late = begin.elapsed().as_millis() > i64::from(CLEAR_TIMEOUT_MS) + CLEAR_LATE_MS;
            match result {
                Err(error) if error != ETIMEDOUT => return Err(error),
                Err(_) if received == 0 && !late => return Ok(()),
                _ => {}
            }
        }
        pr_warn!("could not get rid of old replies from the reader\n");
        Err(EPROTO)
    }

    /// Ends a finger wait. An 04f3:0c00 obeys without a reply. A wait outlives
    /// the program that started it, and even a USB reset.
    fn stop_wait(&self, state: &mut State) -> Result {
        self.send(state, &Request::abort())?;
        self.clear(state, EP_REPLY)
    }

    /// Ends the running operation, if any.
    fn end(&self, state: &mut State) {
        state.session = None;
        if state.waiting {
            state.waiting = false;
            // The next operation stops the wait again if this fails.
            if self.stop_wait(state).is_err() && !self.gone.load(Relaxed) {
                pr_warn!("could not stop the reader\n");
            }
        }
    }

    fn start(&self, start: &Start) -> Result {
        let id = start.id.get(..start.id_len as usize).ok_or(EINVAL)?;
        let id = UserId::new(id, self.variant);
        let slot = u8::try_from(start.slot).map_err(|_| EINVAL)?;
        let operation = match start.operation {
            0 => Operation::Identify,
            1 if !id.is_empty() => Operation::Enroll(id),
            2 => Operation::List,
            3 if !id.is_empty() => Operation::Delete { slot, id },
            4 => Operation::Clear,
            _ => return Err(EINVAL),
        };

        let mut state = self.state.lock();
        if state.session.is_some() {
            return Err(EBUSY);
        }
        self.cancelled.store(false, Relaxed);
        self.stop_wait(&mut state)?;
        state.session = Some(Session::new(operation, self.variant));
        Ok(())
    }

    /// Whether to give up now. A cancel that comes too late has no effect.
    fn is_cancelled(&self, state: &State) -> bool {
        self.cancelled.load(Relaxed) && state.session.as_ref().is_none_or(Session::can_cancel)
    }

    /// Runs the operation up to its next event.
    fn next(&self) -> Result<RawEvent> {
        let mut state = self.state.lock();
        if state.session.is_none() {
            return Err(EINVAL);
        }
        let result = self.run(&mut state);
        match &result {
            // A signal. The wait goes on when the call is repeated; if the
            // program exits instead, closing the file ends the wait.
            Err(error) if *error == ERESTARTSYS => {}
            Err(_) => self.end(&mut state),
            Ok((_, true)) => state.session = None,
            Ok((_, false)) => {}
        }
        result.map(|(event, _)| event)
    }

    /// Returns the event, and whether it is the last one.
    fn run(&self, state: &mut State) -> Result<(RawEvent, bool)> {
        let mut reply = None;
        if state.waiting {
            reply = Some(self.wait_for_finger(state)?);
            state.waiting = false;
        }
        loop {
            if self.is_cancelled(state) {
                return Err(ECANCELED);
            }
            let State {
                buffer, session, ..
            } = &mut *state;
            let session = session.as_mut().ok_or(EINVAL)?;
            let data = reply.take().and_then(|len| buffer.get(..len));
            let event = session.step(data);
            let Event::Transfer(request) = &event else {
                let last = matches!(event, Event::Done | Event::Failed(_));
                return Ok((RawEvent::new(&event), last));
            };
            if request.waits_for_finger() {
                self.clear(state, EP_FINGER)?;
                // Also if sending fails: the reader may have got it anyway.
                state.waiting = true;
                self.send(state, request)?;
                return Ok((RawEvent::empty(EVENT_TOUCH), false));
            }
            reply = Some(self.exchange(state, request)?);
        }
    }

    /// Sends a command and returns the length of the reply in the buffer.
    fn exchange(&self, state: &mut State, request: &Request) -> Result<usize> {
        self.send(state, request)?;
        if request.reply_len == 0 {
            return Ok(0);
        }
        let mut remaining = c_int::try_from(request.timeout_ms).unwrap_or(c_int::MAX);
        loop {
            if self.is_cancelled(state) {
                return Err(ECANCELED);
            }
            let slice = remaining.min(REPLY_POLL_MS);
            match self.receive(state, request.reply_ep, request.reply_len.into(), slice) {
                (Ok(()), received) => return Ok(received),
                (Err(error), received) if error == ETIMEDOUT && received > 0 => {
                    return Ok(received);
                }
                (Err(error), _) if error == ETIMEDOUT && remaining > slice => {
                    remaining -= slice;
                }
                (Err(error), _) => return Err(error),
            }
        }
    }

    /// Waits for the reply to a touch and returns its length.
    fn wait_for_finger(&self, state: &mut State) -> Result<usize> {
        const REPLY_LEN: usize = 2;
        loop {
            if self.cancelled.load(Relaxed) {
                return Err(ECANCELED);
            }
            if current!().signal_pending() {
                return Err(ERESTARTSYS);
            }
            match self.receive(state, EP_FINGER, REPLY_LEN, FINGER_POLL_MS) {
                (Ok(()), received) => return Ok(received),
                (Err(error), 0) if error == ETIMEDOUT => {}
                // The reply came just as the time ran out.
                (Err(error), received) if error == ETIMEDOUT => return Ok(received),
                (Err(error), _) => return Err(error),
            }
        }
    }
}

impl RawEvent {
    fn empty(kind: u32) -> Self {
        Self {
            kind,
            value: 0,
            id_len: 0,
            id: [0; MAX_ID],
        }
    }

    fn new(event: &Event) -> Self {
        let (kind, value, id) = code::event(event);
        let mut raw = Self {
            value,
            ..Self::empty(kind)
        };
        let id = id.map_or(&[][..], |id| id.as_bytes());
        // An ID always fits, see the assertion above.
        if let Some(target) = raw.id.get_mut(..id.len()) {
            target.copy_from_slice(id);
            raw.id_len = id.len() as u32;
        }
        raw
    }
}

kernel::sync::global_lock! {
    // SAFETY: Initialized in the module initializer, before the driver is
    // registered.
    unsafe(uninit) static READER: Mutex<Option<Arc<Reader>>> = None;
}

/// The file `/dev/elanfp`. Each open file holds the `Reader` that was there
/// when it was opened.
struct Node;

#[vtable]
impl MiscDevice for Node {
    #[cfg(not(linux_7_4))]
    type Ptr = Arc<Reader>;
    #[cfg(linux_7_4)]
    type File = Arc<Reader>;

    fn open(_file: &File, _misc: &MiscDeviceRegistration<Self>) -> Result<Arc<Reader>> {
        let reader = READER.lock().as_ref().cloned().ok_or(ENODEV)?;
        if reader.in_use.xchg(true, Full) {
            return Err(EBUSY);
        }
        Ok(reader)
    }

    /// Also called when the program crashes or is killed.
    fn release(reader: Arc<Reader>, _file: &File) {
        reader.end(&mut reader.state.lock());
        reader.in_use.store(false, Release);
    }

    fn ioctl(reader: ArcBorrow<'_, Reader>, _file: &File, cmd: u32, arg: usize) -> Result<isize> {
        let user = |len| UserSlice::new(UserPtr::from_addr(arg), len);
        match cmd {
            IOC_INFO => user(size_of::<Info>()).writer().write(&Info {
                abi: ABI_VERSION,
                vendor: VENDOR,
                product: reader.product,
                enroll_stages: ENROLL_STAGES.into(),
                flags: if reader.variant.can_list() {
                    FLAG_CAN_LIST
                } else {
                    0
                },
            })?,
            IOC_START => {
                let start = user(size_of::<Start>()).reader().read::<Start>()?;
                reader.start(&start)?;
            }
            IOC_NEXT => {
                let event = reader.next()?;
                if let Err(err) = user(size_of::<RawEvent>()).writer().write(&event) {
                    reader.end(&mut reader.state.lock());
                    return Err(err);
                }
            }
            // Does not take the lock, which a waiting `IOC_NEXT` holds.
            IOC_CANCEL => reader.cancelled.store(true, Relaxed),
            _ => return Err(ENOTTY),
        }
        Ok(0)
    }
}

/// Makes a reader available to `open` for as long as this lives.
struct Published(Arc<Reader>);

impl Published {
    fn new(reader: Arc<Reader>) -> Result<Self> {
        let mut current = READER.lock();
        if current.is_some() {
            pr_warn!("only one reader is supported\n");
            return Err(EBUSY);
        }
        *current = Some(reader.clone());
        Ok(Self(reader))
    }
}

impl Drop for Published {
    fn drop(&mut self) {
        *READER.lock() = None;
        self.0.retire();
    }
}

#[pin_data]
struct ElanFp {
    // Dropped in this order: first nobody can open the file any more.
    #[pin]
    _misc: MiscDeviceRegistration<Node>,
    reader: Published,
}

kernel::usb_device_table!(
    USB_TABLE,
    <ElanFp as usb::Driver>::IdInfo,
    [
        (
            usb::DeviceId::from_device_interface_class(VENDOR, 0x0c00, 0xff),
            0x0c00
        ),
        (
            usb::DeviceId::from_device_interface_class(VENDOR, 0x0c4c, 0xff),
            0x0c4c
        ),
    ]
);

impl usb::Driver for ElanFp {
    /// The product ID.
    type IdInfo = u16;
    type Data<'bound> = Self;
    const ID_TABLE: usb::IdTable<Self::IdInfo> = &USB_TABLE;

    fn probe<'bound>(
        interface: &'bound usb::Interface<Core<'_>>,
        _id: &usb::DeviceId,
        product: Option<&'bound u16>,
    ) -> impl PinInit<Self, Error> + 'bound {
        let product = product.copied();
        try_pin_init!(Self {
            reader: {
                let product = product.ok_or(ENODEV)?;
                let device = UsbDevice::from_interface(interface)?;
                let dev: &device::Device<Core<'_>> = interface.as_ref();
                if device.is_external() && !module_parameters::allow_external.value() {
                    dev_warn!(dev, "ignoring a fingerprint reader on an outside port\n");
                    return Err(ENODEV);
                }
                Published::new(Reader::new(device, product)?)?
            },
            _misc <- {
                let options = MiscDeviceOptions { name: c"elanfp" };
                #[cfg(not(linux_7_4))]
                let file = MiscDeviceRegistration::register(options);
                // SAFETY: It is part of the driver's data, which is always dropped.
                #[cfg(linux_7_4)]
                let file = unsafe { MiscDeviceRegistration::register(options, Ok(Node)) };
                file
            },
        })
        .pin_chain(move |this| {
            let dev: &device::Device<Core<'_>> = interface.as_ref();
            dev_info!(
                dev,
                "ELAN fingerprint reader {:04x}:{:04x}\n",
                VENDOR,
                this.reader.0.product
            );
            Ok(())
        })
    }

    fn disconnect<'bound>(_interface: &'bound usb::Interface<Core<'_>>, data: Pin<&Self>) {
        data.reader.0.retire();
    }
}

#[pin_data]
struct ElanFpModule {
    #[pin]
    _driver: driver::Registration<usb::Adapter<ElanFp>>,
}

impl kernel::InPlaceModule for ElanFpModule {
    fn init(module: &'static ThisModule) -> impl PinInit<Self, Error> {
        // SAFETY: Called exactly once, before anything can use the lock.
        unsafe { READER.init() };
        try_pin_init!(Self {
            _driver <- driver::Registration::new(
                <Self as kernel::ModuleMetadata>::NAME,
                module,
            ),
        })
    }
}

module! {
    type: ElanFpModule,
    name: "elanfp",
    authors: ["Jyothi Vikrama Simha Reddy Dirisinapu <jvikramsrd@gmail.com>"],
    description: "ELAN match-on-chip fingerprint reader",
    license: "GPL",
    params: {
        allow_external: bool {
            default: false,
            description: "Also use readers on ports that can be reached from outside",
        },
    },
}
