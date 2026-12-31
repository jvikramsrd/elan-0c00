// SPDX-License-Identifier: LGPL-2.1+
//! Wire format: command encoding and reply decoding.
//!
//! Commands go out on bulk endpoint 0x01. Replies come back on 0x83, except
//! for the two commands that wait for a finger, which answer on 0x84. Every
//! reply starts with 0x40.

/// Bulk OUT endpoint for all commands.
pub const EP_OUT: u8 = 0x01;
/// Bulk IN endpoint for immediate replies.
pub const EP_REPLY: u8 = 0x83;
/// Bulk IN endpoint for replies that wait for a finger.
pub const EP_FINGER: u8 = 0x84;

/// First byte of every command used here and of every reply.
pub const MAGIC: u8 = 0x40;
/// Number of template slots on the chip.
pub const SLOTS: u8 = 10;
/// Touches needed to enroll one finger.
pub const ENROLL_STAGES: u8 = 8;

/// Longest command (commit and delete).
pub const MAX_REQUEST: usize = 72;
/// Longest reply (slot info on 0c00).
pub const MAX_REPLY: usize = 70;
/// Where the user ID starts in a slot info reply.
const ID_OFFSET: usize = 2;

const QUICK_TIMEOUT_MS: u32 = 5_000;
/// The chip stops answering for about five seconds while it erases.
const AFTER_WIPE_TIMEOUT_MS: u32 = 15_000;

/// Differences between products.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Variant {
    /// 0c00: slot info ignores the slot and describes the finger that matched
    /// last, so stored templates cannot be listed. Its reply is longer too.
    /// The chip stores a new template in a slot of its own choice, whatever
    /// slot the commands name, and deletes by user ID.
    LastMatch,
    /// 0c4c: slot info describes the slot that was asked for.
    Standard,
}

impl Variant {
    /// Layout for a USB product ID, or `None` if the product is not supported.
    pub fn from_product_id(pid: u16) -> Option<Self> {
        match pid {
            0x0c00 => Some(Self::LastMatch),
            0x0c4c => Some(Self::Standard),
            _ => None,
        }
    }

    const fn info_len(self) -> usize {
        match self {
            Self::LastMatch => 70,
            Self::Standard => 64,
        }
    }

    /// Whether the chip can tell what each slot holds.
    pub const fn can_list(self) -> bool {
        !matches!(self, Self::LastMatch)
    }

    /// Longest user ID that can be read back in full.
    pub const fn max_user_id(self) -> usize {
        self.info_len() - ID_OFFSET
    }
}

/// The label stored on the chip next to a template.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct UserId {
    buf: [u8; MAX_REPLY],
    len: u8,
}

impl UserId {
    /// Builds an ID, cutting it to what `variant` can read back so that a
    /// stored ID always compares equal to the one that was written.
    pub fn new(bytes: &[u8], variant: Variant) -> Self {
        let bytes = &bytes[..bytes.len().min(variant.max_user_id())];
        // The chip pads with NULs; padding is not part of the ID.
        let len = bytes.iter().rposition(|&b| b != 0).map_or(0, |i| i + 1);
        // A full slot of 0xff is indistinguishable from a deleted slot in slot_info.
        let len = if len == variant.max_user_id() && bytes.iter().all(|&b| b == 0xff) {
            0
        } else {
            len
        };
        let mut buf = [0; MAX_REPLY];
        buf[..len].copy_from_slice(&bytes[..len]);
        Self {
            buf,
            len: len as u8,
        }
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.buf[..usize::from(self.len)]
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
}

impl core::fmt::Debug for UserId {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "\"{}\"", self.as_bytes().escape_ascii())
    }
}

/// One command and how to read its reply.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Request {
    buf: [u8; MAX_REQUEST],
    len: u8,
    /// Reply size to ask for; 0 means the command has no reply.
    pub reply_len: u8,
    /// Endpoint the reply arrives on.
    pub reply_ep: u8,
    /// Reply timeout in milliseconds; 0 waits until cancelled.
    pub timeout_ms: u32,
}

impl Request {
    fn new(command: &[u8], len: usize, reply_len: u8) -> Self {
        let mut buf = [0; MAX_REQUEST];
        buf[0] = MAGIC;
        buf[1..=command.len()].copy_from_slice(command);
        Self {
            buf,
            len: len as u8,
            reply_len,
            reply_ep: EP_REPLY,
            timeout_ms: QUICK_TIMEOUT_MS,
        }
    }

    fn waits(mut self) -> Self {
        self.reply_ep = EP_FINGER;
        self.timeout_ms = 0;
        self
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.buf[..usize::from(self.len)]
    }

    /// Whether the reply only comes once a finger touches the sensor.
    pub fn waits_for_finger(&self) -> bool {
        self.reply_ep == EP_FINGER
    }

    pub fn firmware_version() -> Self {
        Self::new(&[0x19], 2, 2)
    }

    pub fn enrolled_count() -> Self {
        Self::new(&[0xff, 0x04], 3, 2)
    }

    pub(crate) fn enrolled_count_after_wipe() -> Self {
        let mut request = Self::enrolled_count();
        request.timeout_ms = AFTER_WIPE_TIMEOUT_MS;
        request
    }

    pub fn slot_info(slot: u8, variant: Variant) -> Self {
        Self::new(&[0xff, 0x12, slot], 4, variant.info_len() as u8)
    }

    pub fn identify() -> Self {
        Self::new(&[0xff, 0x03], 3, 2).waits()
    }

    pub fn enroll_touch(slot: u8, stage: u8) -> Self {
        Self::new(&[0xff, 0x01, slot, ENROLL_STAGES, stage, 0], 7, 2).waits()
    }

    pub fn check_duplicate() -> Self {
        Self::new(&[0xff, 0x10], 3, 3)
    }

    pub fn commit(slot: u8, id: &UserId) -> Self {
        Self::with_id(0x11, slot, id)
    }

    pub fn delete(slot: u8, id: &UserId) -> Self {
        Self::with_id(0x13, slot, id)
    }

    /// Stops a pending identify or enroll touch.
    pub fn abort() -> Self {
        let mut request = Self::new(&[0xff, 0x02], 3, 2);
        request.timeout_ms = 1_000;
        request
    }

    /// Erases every template on the chip, including other systems'.
    pub fn wipe() -> Self {
        Self::new(&[0xff, 0x99], 3, 0)
    }

    fn with_id(opcode: u8, slot: u8, id: &UserId) -> Self {
        // The slot is sent as a Windows "sub-factor": 0xf5 is the first one.
        let slot = slot.min(SLOTS - 1);
        let mut request = Self::new(&[0xff, opcode, 0xf0 | (slot + 5)], MAX_REQUEST, 2);
        request.buf[4..4 + id.as_bytes().len()].copy_from_slice(id.as_bytes());
        request
    }
}

/// Meaning of the status byte in a two-byte reply.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    /// Success; the value is a slot or a count, depending on the command.
    Ok(u8),
    MoveDown,
    MoveRight,
    MoveUp,
    MoveLeft,
    SensorDirty,
    NotEnoughSurface,
    NotEnrolled,
    StorageFull,
    /// 0xff: the command is not accepted in the current state.
    Refused,
    Unknown(u8),
}

impl From<u8> for Status {
    fn from(byte: u8) -> Self {
        match byte {
            0x00..=0x0f => Self::Ok(byte),
            0x41 => Self::MoveDown,
            0x42 => Self::MoveRight,
            0x43 => Self::MoveUp,
            0x44 => Self::MoveLeft,
            0xdd => Self::StorageFull,
            0xfb => Self::SensorDirty,
            0xfd => Self::NotEnrolled,
            0xfe => Self::NotEnoughSurface,
            0xff => Self::Refused,
            other => Self::Unknown(other),
        }
    }
}

/// The reply does not follow the protocol.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Malformed;

/// Decodes the status byte of a reply.
pub fn status(reply: &[u8]) -> Result<Status, Malformed> {
    match reply {
        [MAGIC, status, ..] => Ok(Status::from(*status)),
        _ => Err(Malformed),
    }
}

/// Contents of one template slot. With [`Variant::LastMatch`], of the slot that
/// matched last.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SlotInfo {
    Empty,
    Used(UserId),
    /// Some firmware hides slot info until a finger has been matched.
    Refused,
}

/// Decodes a slot info reply.
pub fn slot_info(reply: &[u8], variant: Variant) -> Result<SlotInfo, Malformed> {
    match reply.len() {
        2 if reply[0] == MAGIC => Ok(SlotInfo::Refused),
        len if len == variant.info_len() && matches!(status(reply), Ok(Status::Ok(_))) => {
            let id = &reply[ID_OFFSET..];
            // Never-used slots read as zeros, deleted ones as 0xff.
            if id.iter().all(|&b| b == 0) || id.iter().all(|&b| b == 0xff) {
                Ok(SlotInfo::Empty)
            } else {
                Ok(SlotInfo::Used(UserId::new(id, variant)))
            }
        }
        _ => Err(Malformed),
    }
}
