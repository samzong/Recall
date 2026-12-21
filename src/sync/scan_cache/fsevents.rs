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

struct Owned<'a, B: Backend>(Ref, &'a B);
impl<'a, B: Backend> Owned<'a, B> {
    fn new(backend: &'a B, value: Ref) -> Result<Self> {
        ensure!(!value.is_null(), "CoreFoundation allocation failed");
        Ok(Self(value, backend))
    }
    fn string(backend: &'a B, value: &CStr) -> Result<Self> {
        Self::new(backend, unsafe { CFStringCreateWithCString(null(), value.as_ptr(), 0x08000100) })
    }
}
impl<B: Backend> Drop for Owned<'_, B> {
    fn drop(&mut self) {
        self.1.release_cf(self.0);
    }
}

pub(in crate::sync) fn current_event_id() -> u64 {
    unsafe { FSEventsGetCurrentEventId() }
}

pub(super) fn identity(path: &Path, metadata: &std::fs::Metadata) -> Result<(String, u64, u64)> {
    let barrier = current_event_id();
    let uuid = Owned::new(&Native, unsafe {
        FSEventsCopyUUIDForDevice(metadata.dev().try_into().context("invalid device number")?)
    })?;
    let string = Owned::new(&Native, unsafe { CFUUIDCreateString(null(), uuid.0) })?;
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

trait Backend {
    fn current_loop(&self) -> Ref;
    fn create(&self, context: &mut StreamContext, paths: Ref, since: u64) -> Stream;
    fn schedule(&self, stream: Stream, run_loop: Ref, mode: Ref);
    fn start(&self, stream: Stream) -> bool;
    fn run_in_mode(&self, mode: Ref);
    fn stop(&self, stream: Stream);
    fn invalidate(&self, stream: Stream);
    fn release(&self, stream: Stream);
    fn release_cf(&self, value: Ref);
}

struct Native;

impl Backend for Native {
    fn current_loop(&self) -> Ref {
        unsafe { CFRunLoopGetCurrent() }
    }

    fn create(&self, context: &mut StreamContext, paths: Ref, since: u64) -> Stream {
        unsafe {
            FSEventStreamCreate(null(), callback, context, paths, since, 0.01, 0x02 | 0x04 | 0x10)
        }
    }

    fn schedule(&self, stream: Stream, run_loop: Ref, mode: Ref) {
        unsafe { FSEventStreamScheduleWithRunLoop(stream, run_loop, mode) }
    }

    fn start(&self, stream: Stream) -> bool {
        unsafe { FSEventStreamStart(stream) != 0 }
    }

    fn run_in_mode(&self, mode: Ref) {
        unsafe { CFRunLoopRunInMode(mode, 0.05, 1) };
    }

    fn stop(&self, stream: Stream) {
        unsafe { FSEventStreamStop(stream) }
    }

    fn invalidate(&self, stream: Stream) {
        unsafe { FSEventStreamInvalidate(stream) }
    }

    fn release(&self, stream: Stream) {
        unsafe { FSEventStreamRelease(stream) }
    }

    fn release_cf(&self, value: Ref) {
        unsafe { CFRelease(value) }
    }
}

struct ActiveStream<'a, B: Backend> {
    backend: &'a B,
    handle: Stream,
    scheduled: bool,
    started: bool,
}

impl<'a, B: Backend> ActiveStream<'a, B> {
    fn new(backend: &'a B, handle: Stream) -> Result<Self> {
        ensure!(!handle.is_null(), "FSEvents stream creation failed");
        Ok(Self { backend, handle, scheduled: false, started: false })
    }

    fn start(&mut self, run_loop: Ref, mode: Ref) -> Result<()> {
        self.backend.schedule(self.handle, run_loop, mode);
        self.scheduled = true;
        self.started = self.backend.start(self.handle);
        ensure!(self.started, "FSEvents stream start failed");
        Ok(())
    }
}

impl<B: Backend> Drop for ActiveStream<'_, B> {
    fn drop(&mut self) {
        if self.started {
            self.backend.stop(self.handle);
        }
        if self.scheduled {
            self.backend.invalidate(self.handle);
        }
        self.backend.release(self.handle);
    }
}

pub(super) fn replay(path: &Path, since: u64) -> Result<Vec<(PathBuf, bool)>> {
    replay_with(&Native, path, since, Duration::from_secs(2))
}

fn replay_with(
    backend: &impl Backend,
    path: &Path,
    since: u64,
    timeout: Duration,
) -> Result<Vec<(PathBuf, bool)>> {
    let run_loop = backend.current_loop();
    ensure!(!run_loop.is_null(), "FSEvents run loop unavailable");
    let name = CString::new(path.as_os_str().as_bytes())?;
    let string = Owned::string(backend, &name)?;
    let array =
        Owned::new(backend, unsafe { CFArrayCreate(null(), &raw const string.0, 1, null()) })?;
    let mode = Owned::string(backend, c"RecallScanReplay")?;
    let mut state = Box::<Replay>::default();
    let mut context = StreamContext {
        version: 0,
        info: (&raw mut *state).cast(),
        retain: None,
        release: None,
        description: None,
    };
    let mut stream = ActiveStream::new(backend, backend.create(&mut context, array.0, since))?;
    stream.start(run_loop, mode.0)?;
    let deadline = Instant::now() + timeout;
    loop {
        backend.run_in_mode(mode.0);
        if state.done || state.gap || Instant::now() >= deadline {
            break;
        }
    }
    drop(stream);
    ensure!(state.done && !state.gap, "FSEvents history is incomplete");
    Ok(state.events.into_iter().map(|(path, flags)| (path, flags & (1 | 0x20000) != 0)).collect())
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};

    use super::*;

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Outcome {
        NoLoop,
        NoStream,
        StartFailed,
        Gap,
        Timeout,
        Done,
    }

    struct Recorder {
        outcome: Outcome,
        calls: RefCell<Vec<&'static str>>,
        info: Cell<*mut c_void>,
        released: RefCell<Vec<Ref>>,
    }

    impl Recorder {
        fn new(outcome: Outcome) -> Self {
            Self {
                outcome,
                calls: RefCell::default(),
                info: Cell::default(),
                released: RefCell::default(),
            }
        }

        fn record(&self, call: &'static str) {
            self.calls.borrow_mut().push(call);
        }

        fn handle(&self) -> Stream {
            std::ptr::from_ref(self).cast_mut().cast()
        }
    }

    impl Backend for Recorder {
        fn current_loop(&self) -> Ref {
            self.record("loop");
            if self.outcome == Outcome::NoLoop { null() } else { self.handle() }
        }

        fn create(&self, context: &mut StreamContext, _: Ref, _: u64) -> Stream {
            self.record("create");
            self.info.set(context.info);
            if self.outcome == Outcome::NoStream { std::ptr::null_mut() } else { self.handle() }
        }

        fn schedule(&self, _: Stream, _: Ref, _: Ref) {
            self.record("schedule");
        }

        fn start(&self, _: Stream) -> bool {
            self.record("start");
            self.outcome != Outcome::StartFailed
        }

        fn run_in_mode(&self, _: Ref) {
            self.record("run");
            let flags = match self.outcome {
                Outcome::Done => [0, 0x20000, 0x10],
                Outcome::Gap => [0, 0x02, 0x10],
                _ => return,
            };
            let mut paths = [c"/file".as_ptr(), c"/dir".as_ptr(), c"".as_ptr()];
            unsafe {
                callback(
                    null(),
                    self.info.get(),
                    paths.len(),
                    paths.as_mut_ptr().cast(),
                    flags.as_ptr(),
                    null(),
                );
            }
        }

        fn stop(&self, _: Stream) {
            self.record("stop");
        }

        fn invalidate(&self, _: Stream) {
            self.record("invalidate");
        }

        fn release(&self, _: Stream) {
            self.record("release");
            self.info.set(std::ptr::null_mut());
        }

        fn release_cf(&self, value: Ref) {
            self.released.borrow_mut().push(value);
            Native.release_cf(value);
        }
    }

    #[test]
    fn unscheduled_stream_only_releases() -> Result<()> {
        let backend = Recorder::new(Outcome::Done);
        drop(ActiveStream::new(&backend, backend.handle())?);
        assert_eq!(*backend.calls.borrow(), ["release"]);
        Ok(())
    }

    #[test]
    fn replay_cleanup_follows_stream_state() -> Result<()> {
        let started =
            ["loop", "create", "schedule", "start", "run", "stop", "invalidate", "release"];
        for (outcome, calls, error) in [
            (Outcome::NoLoop, &["loop"][..], Some("FSEvents run loop unavailable")),
            (Outcome::NoStream, &["loop", "create"], Some("FSEvents stream creation failed")),
            (
                Outcome::StartFailed,
                &["loop", "create", "schedule", "start", "invalidate", "release"],
                Some("FSEvents stream start failed"),
            ),
            (Outcome::Gap, &started, Some("FSEvents history is incomplete")),
            (Outcome::Timeout, &started, Some("FSEvents history is incomplete")),
            (Outcome::Done, &started, None),
        ] {
            let backend = Recorder::new(outcome);
            let timeout =
                if outcome == Outcome::Timeout { Duration::ZERO } else { Duration::from_secs(2) };
            let result = replay_with(&backend, Path::new("/"), 1, timeout);
            assert_eq!(*backend.calls.borrow(), calls);
            let released = backend.released.borrow();
            assert_eq!(released.len(), if outcome == Outcome::NoLoop { 0 } else { 3 });
            assert_eq!(
                released.iter().collect::<std::collections::HashSet<_>>().len(),
                released.len()
            );
            if let Some(message) = error {
                assert_eq!(result.err().context("expected replay failure")?.to_string(), message);
            } else {
                assert_eq!(
                    result?,
                    [(PathBuf::from("/file"), false), (PathBuf::from("/dir"), true)]
                );
            }
        }
        Ok(())
    }

    #[test]
    fn native_replay_reports_file_after_barrier() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let root = directory.path().canonicalize()?;
        let (uuid, inode, barrier) = identity(&root, &root.metadata()?)?;
        assert!(!uuid.is_empty() && barrier > 0);
        assert_eq!(inode, root.metadata()?.ino());
        let file = root.join("session.jsonl");
        std::fs::write(&file, "first")?;
        std::fs::write(&file, "second")?;
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let events = replay(&root, barrier)?;
            if events.iter().any(|(path, _)| path == &file) {
                return Ok(());
            }
            ensure!(
                Instant::now() < deadline,
                "missing file event for {} in {events:?}",
                file.display()
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}
