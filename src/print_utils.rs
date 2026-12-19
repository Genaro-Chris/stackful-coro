// ---------------------------------------------------------------------------
// Tiny helpers for the demo (write to stdout via syscall)
// ---------------------------------------------------------------------------

use core::{
    fmt::{self, Write},
    hint::spin_loop,
    sync::atomic::{AtomicBool, Ordering},
};

use crate::{syscall, syscallconstants::SyscallConstants};

const STDOUT_FD: i32 = 1;
const STDERR_FD: i32 = 2;
const PRINT_BUF_SIZE: usize = 512;

struct SpinLock {
    locked: AtomicBool,
}

impl SpinLock {
    const fn new() -> Self {
        Self {
            locked: AtomicBool::new(false),
        }
    }

    fn lock(&self) -> SpinLockGuard<'_> {
        while self
            .locked
            .compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed)
            .is_err()
        {
            while self.locked.load(Ordering::Relaxed) {
                spin_loop();
            }
        }
        SpinLockGuard { lock: self }
    }
}

struct SpinLockGuard<'a> {
    lock: &'a SpinLock,
}

impl Drop for SpinLockGuard<'_> {
    fn drop(&mut self) {
        self.lock.locked.store(false, Ordering::Release);
    }
}

static STDOUT_LOCK: SpinLock = SpinLock::new();
static STDERR_LOCK: SpinLock = SpinLock::new();

fn write_all(fd: i32, mut data: &[u8]) {
    const EINTR: i64 = -4;
    while !data.is_empty() {
        let written = sys_write(fd, data.as_ptr(), data.len());
        if written > 0 {
            data = &data[written as usize..];
        } else if written == EINTR {
            continue;
        } else {
            break;
        }
    }
}

fn write_all_locked(fd: i32, data: &[u8]) {
    let _guard = match fd {
        STDOUT_FD => Some(STDOUT_LOCK.lock()),
        STDERR_FD => Some(STDERR_LOCK.lock()),
        _ => None,
    };
    write_all(fd, data);
}

struct FdWriter<const N: usize = PRINT_BUF_SIZE> {
    fd: i32,
    buf: [u8; N],
    len: usize,
}

impl<const N: usize> FdWriter<N> {
    const fn new(fd: i32) -> Self {
        Self {
            fd,
            buf: [0; N],
            len: 0,
        }
    }

    fn flush(&mut self) {
        if self.len > 0 {
            write_all_locked(self.fd, &self.buf[..self.len]);
            self.len = 0;
        }
    }
}

impl<const N: usize> Write for FdWriter<N> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        let mut bytes = s.as_bytes();
        while !bytes.is_empty() {
            if self.len == 0 && bytes.len() >= N {
                write_all_locked(self.fd, bytes);
                break;
            }
            if self.len == N {
                self.flush();
            }
            let space = N - self.len;
            let take = bytes.len().min(space);
            self.buf[self.len..self.len + take].copy_from_slice(&bytes[..take]);
            self.len += take;
            bytes = &bytes[take..];
        }
        Ok(())
    }
}

impl<const N: usize> Drop for FdWriter<N> {
    fn drop(&mut self) {
        self.flush();
    }
}

fn write_fmt(fd: i32, args: fmt::Arguments<'_>, newline: bool) {
    let mut writer = FdWriter::<PRINT_BUF_SIZE>::new(fd);
    let _ = fmt::write(&mut writer, args);
    if newline {
        let _ = writer.write_str("\n");
    }
    writer.flush();
}

#[doc(hidden)]
pub fn _print(args: fmt::Arguments<'_>) {
    write_fmt(STDOUT_FD, args, false);
}

#[doc(hidden)]
pub fn _println(args: fmt::Arguments<'_>) {
    write_fmt(STDOUT_FD, args, true);
}

#[doc(hidden)]
pub fn _eprint(args: fmt::Arguments<'_>) {
    write_fmt(STDERR_FD, args, false);
}

#[doc(hidden)]
pub fn _eprintln(args: fmt::Arguments<'_>) {
    write_fmt(STDERR_FD, args, true);
}

/// Prints to standard output without a newline, using `core::fmt` formatting.
#[macro_export]
macro_rules! print {
    ($($arg:tt)*) => {{
        $crate::print_utils::_print(core::format_args!($($arg)*));
    }};
}

/// Prints to standard output with a trailing newline, using `core::fmt` formatting.
#[macro_export]
macro_rules! println {
    () => {
        $crate::print!("\n")
    };
    ($($arg:tt)*) => {{
        $crate::print_utils::_println(core::format_args!($($arg)*));
    }};
}

/// Prints to standard error without a newline, using `core::fmt` formatting.
#[macro_export]
macro_rules! eprint {
    ($($arg:tt)*) => {{
        $crate::print_utils::_eprint(core::format_args!($($arg)*));
    }};
}

/// Prints to standard error with a trailing newline, using `core::fmt` formatting.
#[macro_export]
macro_rules! eprintln {
    () => {
        $crate::eprint!("\n")
    };
    ($($arg:tt)*) => {{
        $crate::print_utils::_eprintln(core::format_args!($($arg)*));
    }};
}

fn sys_write(fd: i32, buf: *const u8, len: usize) -> i64 {
    syscall!(SyscallConstants::write, fd as i64, buf as i64, len as i64)
}
