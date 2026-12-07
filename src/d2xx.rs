//! FTDI D2XX access on Windows, for a probe whose FT232R has no virtual COM port.
//!
//! `ftd2xx.dll` is installed with the FTDI driver. It is loaded at run time; without it
//! the program lists no D2XX devices. Function signatures follow FTDI's `ftd2xx.h`.

use std::ffi::{CStr, CString, c_char, c_void};
use std::io;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use crate::device::{D2xxDevice, Link};

type Handle = *mut c_void;
type Status = u32;

const FT_OK: Status = 0;
const FT_OPEN_BY_SERIAL_NUMBER: u32 = 1;
const FT_BITS_8: u8 = 8;
const FT_STOP_BITS_1: u8 = 0;
const FT_PARITY_NONE: u8 = 0;
const FT_FLOW_NONE: u16 = 0;
const FT_PURGE_RX: u32 = 1;
const FT_PURGE_TX: u32 = 2;

type CreateDeviceInfoList = unsafe extern "system" fn(*mut u32) -> Status;
type GetDeviceInfoDetail = unsafe extern "system" fn(
    u32,
    *mut u32,
    *mut u32,
    *mut u32,
    *mut u32,
    *mut c_char,
    *mut c_char,
    *mut Handle,
) -> Status;
type OpenEx = unsafe extern "system" fn(*mut c_void, u32, *mut Handle) -> Status;
type Close = unsafe extern "system" fn(Handle) -> Status;
type SetBaudRate = unsafe extern "system" fn(Handle, u32) -> Status;
type SetDataCharacteristics = unsafe extern "system" fn(Handle, u8, u8, u8) -> Status;
type SetFlowControl = unsafe extern "system" fn(Handle, u16, u8, u8) -> Status;
type SetTimeouts = unsafe extern "system" fn(Handle, u32, u32) -> Status;
type Purge = unsafe extern "system" fn(Handle, u32) -> Status;
type GetQueueStatus = unsafe extern "system" fn(Handle, *mut u32) -> Status;
type ReadWrite = unsafe extern "system" fn(Handle, *mut c_void, u32, *mut u32) -> Status;

struct Api {
    _library: libloading::Library,
    create_device_info_list: CreateDeviceInfoList,
    get_device_info_detail: GetDeviceInfoDetail,
    open_ex: OpenEx,
    close: Close,
    set_baud_rate: SetBaudRate,
    set_data_characteristics: SetDataCharacteristics,
    set_flow_control: SetFlowControl,
    set_timeouts: SetTimeouts,
    purge: Purge,
    get_queue_status: GetQueueStatus,
    read: ReadWrite,
    write: ReadWrite,
}

fn load() -> Option<Api> {
    // SAFETY: ftd2xx.dll is FTDI's driver library; loading it runs no code that
    // depends on this process. Each symbol is cast to the signature in ftd2xx.h, and
    // the copied function pointers stay valid because `_library` is kept with them.
    unsafe {
        // The FTDI driver installs the DLL in System32. Search only there: the
        // default search starts in the folder of the executable, which can be a
        // writable downloads folder.
        let library: libloading::Library = libloading::os::windows::Library::load_with_flags(
            "ftd2xx.dll",
            libloading::os::windows::LOAD_LIBRARY_SEARCH_SYSTEM32,
        )
        .ok()?
        .into();
        macro_rules! symbol {
            ($name:literal) => {
                *library.get($name).ok()?
            };
        }
        Some(Api {
            create_device_info_list: symbol!(b"FT_CreateDeviceInfoList\0"),
            get_device_info_detail: symbol!(b"FT_GetDeviceInfoDetail\0"),
            open_ex: symbol!(b"FT_OpenEx\0"),
            close: symbol!(b"FT_Close\0"),
            set_baud_rate: symbol!(b"FT_SetBaudRate\0"),
            set_data_characteristics: symbol!(b"FT_SetDataCharacteristics\0"),
            set_flow_control: symbol!(b"FT_SetFlowControl\0"),
            set_timeouts: symbol!(b"FT_SetTimeouts\0"),
            purge: symbol!(b"FT_Purge\0"),
            get_queue_status: symbol!(b"FT_GetQueueStatus\0"),
            read: symbol!(b"FT_Read\0"),
            write: symbol!(b"FT_Write\0"),
            _library: library,
        })
    }
}

fn api() -> Option<&'static Api> {
    static API: OnceLock<Option<Api>> = OnceLock::new();
    API.get_or_init(load).as_ref()
}

fn status_text(status: Status) -> &'static str {
    match status {
        1 => "invalid handle",
        2 => "device not found",
        3 => "device not opened (in use by another program?)",
        4 => "I/O error",
        5 => "insufficient resources",
        6 => "invalid parameter",
        _ => "D2XX error",
    }
}

fn check(status: Status, call: &str) -> io::Result<()> {
    if status == FT_OK {
        Ok(())
    } else {
        Err(io::Error::other(format!(
            "{call} failed: {} ({status})",
            status_text(status)
        )))
    }
}

fn text(buffer: &[c_char]) -> String {
    // SAFETY: the buffer is zeroed before the call and one byte longer than any
    // string FTDI writes, so it always holds a terminating NUL.
    unsafe { CStr::from_ptr(buffer.as_ptr()) }
        .to_string_lossy()
        .into_owned()
}

/// FTDI devices that the D2XX driver sees. Empty without `ftd2xx.dll`.
pub fn devices() -> Vec<D2xxDevice> {
    let Some(api) = api() else {
        return Vec::new();
    };
    let mut count = 0u32;
    // SAFETY: `count` is a valid out pointer.
    if unsafe { (api.create_device_info_list)(&mut count) } != FT_OK {
        return Vec::new();
    }
    let mut out = Vec::new();
    for index in 0..count {
        let (mut flags, mut kind, mut id, mut location) = (0u32, 0u32, 0u32, 0u32);
        let mut serial: [c_char; 17] = [0; 17];
        let mut description: [c_char; 65] = [0; 65];
        let mut handle: Handle = std::ptr::null_mut();
        // SAFETY: all out pointers are valid; the serial and description buffers are
        // at least the 16 and 64 bytes that ftd2xx.h specifies, plus a NUL.
        let status = unsafe {
            (api.get_device_info_detail)(
                index,
                &mut flags,
                &mut kind,
                &mut id,
                &mut location,
                serial.as_mut_ptr(),
                description.as_mut_ptr(),
                &mut handle,
            )
        };
        if status != FT_OK {
            continue;
        }
        out.push(D2xxDevice {
            serial: text(&serial),
            description: text(&description),
            vid: (id >> 16) as u16,
            pid: (id & 0xffff) as u16,
        });
    }
    out
}

/// An open D2XX device at 19200 8N1 without flow control.
pub struct D2xxLink {
    api: &'static Api,
    handle: Handle,
    name: String,
}

// SAFETY: the handle is owned by one `D2xxLink` and used by one thread at a time;
// the D2XX library allows a handle to move between threads.
unsafe impl Send for D2xxLink {}

/// Opens the device with this serial number.
pub fn open(serial: &str, name: &str) -> io::Result<D2xxLink> {
    let api = api().ok_or_else(|| io::Error::other("ftd2xx.dll is not installed"))?;
    let c_serial = CString::new(serial).map_err(io::Error::other)?;
    let mut handle: Handle = std::ptr::null_mut();
    // SAFETY: `c_serial` is a NUL-terminated string that outlives the call.
    check(
        unsafe {
            (api.open_ex)(
                c_serial.as_ptr() as *mut c_void,
                FT_OPEN_BY_SERIAL_NUMBER,
                &mut handle,
            )
        },
        "FT_OpenEx",
    )?;
    let link = D2xxLink {
        api,
        handle,
        name: name.to_owned(),
    };
    // SAFETY: `handle` is open until `link` is dropped.
    unsafe {
        check(
            (api.set_baud_rate)(handle, crate::device::BAUD_RATE),
            "FT_SetBaudRate",
        )?;
        check(
            (api.set_data_characteristics)(handle, FT_BITS_8, FT_STOP_BITS_1, FT_PARITY_NONE),
            "FT_SetDataCharacteristics",
        )?;
        check(
            (api.set_flow_control)(handle, FT_FLOW_NONE, 0, 0),
            "FT_SetFlowControl",
        )?;
        check((api.set_timeouts)(handle, 100, 1000), "FT_SetTimeouts")?;
        check((api.purge)(handle, FT_PURGE_RX | FT_PURGE_TX), "FT_Purge")?;
    }
    Ok(link)
}

impl Link for D2xxLink {
    fn send(&mut self, bytes: &[u8]) -> io::Result<()> {
        let mut written = 0u32;
        // SAFETY: `bytes` is valid for its length; FT_Write only reads from it.
        check(
            unsafe {
                (self.api.write)(
                    self.handle,
                    bytes.as_ptr() as *mut c_void,
                    bytes.len() as u32,
                    &mut written,
                )
            },
            "FT_Write",
        )?;
        if written as usize != bytes.len() {
            return Err(io::Error::new(
                io::ErrorKind::WriteZero,
                "FT_Write wrote too little",
            ));
        }
        Ok(())
    }

    /// Polls the receive queue, so a short reply returns without waiting for a full buffer.
    fn receive(&mut self, buf: &mut [u8], timeout: Duration) -> io::Result<usize> {
        let deadline = Instant::now() + timeout;
        loop {
            let mut queued = 0u32;
            // SAFETY: `queued` is a valid out pointer.
            check(
                unsafe { (self.api.get_queue_status)(self.handle, &mut queued) },
                "FT_GetQueueStatus",
            )?;
            if queued > 0 {
                let wanted = (queued as usize).min(buf.len()) as u32;
                let mut got = 0u32;
                // SAFETY: `buf` has room for `wanted` bytes.
                check(
                    unsafe {
                        (self.api.read)(self.handle, buf.as_mut_ptr().cast(), wanted, &mut got)
                    },
                    "FT_Read",
                )?;
                if got > 0 {
                    return Ok(got as usize);
                }
            }
            if Instant::now() >= deadline {
                return Err(io::Error::new(io::ErrorKind::TimedOut, "no data"));
            }
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn discard_input(&mut self) -> io::Result<()> {
        // SAFETY: the handle is open.
        check(
            unsafe { (self.api.purge)(self.handle, FT_PURGE_RX) },
            "FT_Purge",
        )
    }

    fn name(&self) -> Option<String> {
        Some(self.name.clone())
    }
}

impl Drop for D2xxLink {
    fn drop(&mut self) {
        // SAFETY: the handle was opened by FT_OpenEx and is closed once here.
        unsafe {
            (self.api.close)(self.handle);
        }
    }
}
