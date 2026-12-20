use std::ffi::{CStr, CString, c_char, c_void};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::ptr::null;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, ensure};

type Ref = *const c_void;
type Stream = *mut c_void;
type Callback = unsafe extern "C" fn(Ref, *mut c_void, usize, *mut c_void, *const u32, *const u64);

#[repr(C)]
struct StreamContext {
    version: isize,
    info: *mut c_void,
    retain: Option<unsafe extern "C" fn(Ref) -> Ref>,
    release: Option<unsafe extern "C" fn(Ref)>,
    description: Option<unsafe extern "C" fn(Ref) -> Ref>,
}

#[link(name = "CoreServices", kind = "framework")]
unsafe extern "C" {
    fn FSEventsGetCurrentEventId() -> u64;
    fn FSEventsCopyUUIDForDevice(device: i32) -> Ref;
    fn FSEventStreamCreate(
        allocator: Ref,
        callback: Callback,
        context: *mut StreamContext,
        paths: Ref,
        since: u64,
        latency: f64,
        flags: u32,
    ) -> Stream;
    fn FSEventStreamScheduleWithRunLoop(stream: Stream, run_loop: Ref, mode: Ref);
    fn FSEventStreamStart(stream: Stream) -> u8;
    fn FSEventStreamStop(stream: Stream);
    fn FSEventStreamInvalidate(stream: Stream);
    fn FSEventStreamRelease(stream: Stream);
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFStringCreateWithCString(allocator: Ref, string: *const c_char, encoding: u32) -> Ref;
    fn CFStringGetCString(string: Ref, buffer: *mut c_char, size: isize, encoding: u32) -> u8;
    fn CFUUIDCreateString(allocator: Ref, uuid: Ref) -> Ref;
    fn CFArrayCreate(allocator: Ref, values: *const Ref, count: isize, callbacks: Ref) -> Ref;
    fn CFRelease(value: Ref);
    fn CFRunLoopGetCurrent() -> Ref;
    fn CFRunLoopRunInMode(mode: Ref, seconds: f64, return_after_source: u8) -> i32;
}

struct Owned(Ref);
impl Owned {
    fn new(value: Ref) -> Result<Self> {
        ensure!(!value.is_null(), "CoreFoundation allocation failed");
        Ok(Self(value))
    }
    fn string(value: &CStr) -> Result<Self> {
        Self::new(unsafe { CFStringCreateWithCString(null(), value.as_ptr(), 0x08000100) })
    }
}
impl Drop for Owned {
    fn drop(&mut self) {
        unsafe { CFRelease(self.0) }
    }
}

pub(super) fn identity(path: &Path, metadata: &std::fs::Metadata) -> Result<(String, u64, u64)> {
    let barrier = unsafe { FSEventsGetCurrentEventId() };
    let uuid = Owned::new(unsafe {
        FSEventsCopyUUIDForDevice(metadata.dev().try_into().context("invalid device number")?)
    })?;
    let string = Owned::new(unsafe { CFUUIDCreateString(null(), uuid.0) })?;
    let mut buffer = [0u8; 128];
    let capacity = isize::try_from(buffer.len())?;
    ensure!(
        unsafe { CFStringGetCString(string.0, buffer.as_mut_ptr().cast(), capacity, 0x08000100) }
            != 0,
        "invalid volume UUID for {}",
        path.display()
    );
    let uuid = CStr::from_bytes_until_nul(&buffer)?.to_str()?.to_string();
    Ok((uuid, metadata.ino(), barrier))
}

#[derive(Default)]
struct Replay {
    done: bool,
    gap: bool,
    events: Vec<(PathBuf, u32)>,
}

unsafe extern "C" fn callback(
    _: Ref,
    info: *mut c_void,
    count: usize,
    paths: *mut c_void,
    flags: *const u32,
    _: *const u64,
) {
    if info.is_null() {
        return;
    }
    let state = unsafe { &mut *info.cast::<Replay>() };
    if count == 0 {
        return;
    }
    if paths.is_null() || flags.is_null() || count > 1_000_000 {
        state.gap = true;
        return;
    }
    let flags = unsafe { std::slice::from_raw_parts(flags, count) };
    let paths = unsafe { std::slice::from_raw_parts(paths.cast::<*const c_char>(), count) };
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        for (&flag, &path) in flags.iter().zip(paths) {
            if flag & (0x02 | 0x04 | 0x08 | 0x20 | 0x40 | 0x80) != 0 {
                state.gap = true;
                continue;
            }
            if flag & 0x10 != 0 {
                state.done = true;
                continue;
            }
            if path.is_null() {
                state.gap = true;
                continue;
            }
            let bytes = unsafe { CStr::from_ptr(path) }.to_bytes();
            state.events.push((PathBuf::from(std::ffi::OsStr::from_bytes(bytes)), flag));
        }
    }));
    if result.is_err() {
        state.gap = true;
    }
}

struct ActiveStream {
    handle: Stream,
    started: bool,
}
impl Drop for ActiveStream {
    fn drop(&mut self) {
        if self.started {
            unsafe { FSEventStreamStop(self.handle) };
        }
        unsafe { FSEventStreamInvalidate(self.handle) };
        unsafe { FSEventStreamRelease(self.handle) };
    }
}

pub(super) fn replay(path: &Path, since: u64) -> Result<Vec<(PathBuf, bool)>> {
    let name = CString::new(path.as_os_str().as_bytes())?;
    let string = Owned::string(&name)?;
    let array = Owned::new(unsafe { CFArrayCreate(null(), &raw const string.0, 1, null()) })?;
    let mode = Owned::string(c"RecallScanReplay")?;
    let mut state = Box::<Replay>::default();
    let mut context = StreamContext {
        version: 0,
        info: (&raw mut *state).cast(),
        retain: None,
        release: None,
        description: None,
    };
    let run_loop = unsafe { CFRunLoopGetCurrent() };
    ensure!(!run_loop.is_null(), "FSEvents run loop unavailable");
    let stream = unsafe {
        FSEventStreamCreate(
            null(),
            callback,
            &raw mut context,
            array.0,
            since,
            0.01,
            0x02 | 0x04 | 0x10,
        )
    };
    ensure!(!stream.is_null(), "FSEvents stream creation failed");
    let mut stream = ActiveStream { handle: stream, started: false };
    unsafe { FSEventStreamScheduleWithRunLoop(stream.handle, run_loop, mode.0) };
    ensure!(unsafe { FSEventStreamStart(stream.handle) } != 0, "FSEvents stream start failed");
    stream.started = true;
    let deadline = Instant::now() + Duration::from_secs(2);
    while !state.done && !state.gap && Instant::now() < deadline {
        unsafe { CFRunLoopRunInMode(mode.0, 0.05, 1) };
    }
    drop(stream);
    ensure!(state.done && !state.gap, "FSEvents history is incomplete");
    Ok(state.events.into_iter().map(|(path, flags)| (path, flags & (1 | 0x20000) != 0)).collect())
}
