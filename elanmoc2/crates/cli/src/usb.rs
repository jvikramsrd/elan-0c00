// SPDX-License-Identifier: LGPL-2.1-or-later
//! Just enough of Linux usbfs to run bulk transfers, without libusb.

use std::ffi::{c_int, c_uint, c_ulong, c_void};
use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};

const VENDOR: u16 = 0x04f3;

/// `struct usbdevfs_bulktransfer`
#[repr(C)]
struct BulkTransfer {
    ep: c_uint,
    len: c_uint,
    timeout_ms: c_uint,
    data: *mut c_void,
}

// From <linux/usbdevice_fs.h>, using the generic _IOC layout (x86, Arm, RISC-V).
const fn ioc(dir: c_ulong, nr: c_ulong, size: usize) -> c_ulong {
    dir << 30 | (size as c_ulong) << 16 | (b'U' as c_ulong) << 8 | nr
}
const BULK: c_ulong = ioc(3, 2, size_of::<BulkTransfer>());
const CLAIM: c_ulong = ioc(2, 15, size_of::<c_uint>());
const RELEASE: c_ulong = ioc(2, 16, size_of::<c_uint>());
const RESET: c_ulong = ioc(0, 20, 0);

extern "C" {
    fn ioctl(fd: c_int, request: c_ulong, ...) -> c_int;
}

pub struct Device {
    file: File,
    pub product_id: u16,
    pub path: PathBuf,
}

impl Device {
    /// Opens the first supported reader.
    pub fn open(supported: impl Fn(u16) -> bool) -> io::Result<Self> {
        for entry in fs::read_dir("/sys/bus/usb/devices")? {
            let dir = entry?.path();
            let Some(pid) = product_id(&dir).filter(|&pid| supported(pid)) else {
                continue;
            };
            let number = |name| -> io::Result<u32> {
                let text = fs::read_to_string(dir.join(name))?;
                text.trim().parse().map_err(io::Error::other)
            };
            let path = PathBuf::from(format!(
                "/dev/bus/usb/{:03}/{:03}",
                number("busnum")?,
                number("devnum")?
            ));
            let file = OpenOptions::new().read(true).write(true).open(&path)?;
            let device = Self { file, product_id: pid, path };
            device.interface_ioctl(CLAIM)?;
            return Ok(device);
        }
        Err(io::Error::new(io::ErrorKind::NotFound, "no supported ELAN reader found"))
    }

    fn interface_ioctl(&self, request: c_ulong) -> io::Result<()> {
        let mut interface: c_uint = 0;
        // SAFETY: both requests take a pointer to an unsigned int.
        check(unsafe { ioctl(self.file.as_raw_fd(), request, &mut interface as *mut c_uint) })?;
        Ok(())
    }

    /// Resets the reader like libfprint does when it opens it.
    pub fn reset(&self) -> io::Result<()> {
        self.interface_ioctl(RELEASE)?;
        // SAFETY: the request takes no argument.
        check(unsafe { ioctl(self.file.as_raw_fd(), RESET) })?;
        self.interface_ioctl(CLAIM)
    }

    /// Runs one bulk transfer and returns the number of bytes moved. A timeout
    /// of 0 waits forever; a signal ends the wait with `Interrupted`.
    fn bulk(&self, ep: u8, data: *mut u8, len: usize, timeout_ms: u32) -> io::Result<usize> {
        let mut transfer =
            BulkTransfer { ep: ep.into(), len: len as c_uint, timeout_ms, data: data.cast() };
        // SAFETY: `data` is valid for `len` bytes for the length of the call;
        // callers pass a live slice, writable for IN endpoints.
        let moved = check(unsafe {
            ioctl(self.file.as_raw_fd(), BULK, &mut transfer as *mut BulkTransfer)
        })?;
        Ok(moved as usize)
    }

    pub fn write(&self, ep: u8, data: &[u8], timeout_ms: u32) -> io::Result<()> {
        let sent = self.bulk(ep, data.as_ptr().cast_mut(), data.len(), timeout_ms)?;
        if sent == data.len() {
            Ok(())
        } else {
            Err(io::ErrorKind::WriteZero.into())
        }
    }

    pub fn read(&self, ep: u8, len: usize, timeout_ms: u32) -> io::Result<Vec<u8>> {
        let mut data = vec![0; len];
        let received = self.bulk(ep, data.as_mut_ptr(), len, timeout_ms)?;
        data.truncate(received);
        Ok(data)
    }
}

impl Drop for Device {
    fn drop(&mut self) {
        // Closing the file releases the interface anyway.
        let _ = self.interface_ioctl(RELEASE);
    }
}

fn product_id(dir: &Path) -> Option<u16> {
    let id = |name| u16::from_str_radix(fs::read_to_string(dir.join(name)).ok()?.trim(), 16).ok();
    (id("idVendor")? == VENDOR).then(|| id("idProduct"))?
}

fn check(result: c_int) -> io::Result<c_int> {
    if result < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(result)
    }
}
