use core::arch::asm;

use crate::thread::Thread;

#[cfg(all(
    target_arch = "x86_64",
    not(any(target_os = "windows", target_os = "uefi"))
))]
use crate::{syscall, syscallconstants::SyscallConstants};

impl Thread {
    #[cfg(all(
        target_arch = "x86_64",
        not(any(target_os = "windows", target_os = "uefi"))
    ))]
    /// Returns the Linux Thread ID (TID) using the raw gettid syscall.
    pub fn get_thread_id() -> i32 {
        let tid: i32;
        unsafe {
            asm!(
            "syscall",
            in("rax") 186, // SYS_gettid on x86_64
            lateout("eax") tid,
            out("rcx") _,
            // Clobbered by syscall
            out("r11") _,
            // Clobbered by syscall
            options(nostack, nomem, preserves_flags)

            );
        }

        tid
    }

    #[cfg(target_arch = "aarch64")]
    /// Returns the Linux Thread ID (TID) on AArch64.
    pub fn get_thread_id() -> i32 {
        let tid: i32;
        unsafe {
            asm!(
            "svc 0",
            in("x8") 178, // SYS_gettid on aarch64
            lateout("w0") tid,

            options(nostack, nomem, preserves_flags)

            );
        }
        tid
    }

    #[cfg(all(target_arch = "x86_64", any(target_os = "windows", target_os = "uefi")))]
    /// Returns the current thread pseudo-handle (-2) without a syscall.
    pub fn get_current_thread_pseudo_handle() -> isize {
        -2
    }

    #[cfg(all(target_arch = "x86_64", any(target_os = "windows", target_os = "uefi")))]
    /// Uses a raw syscall to duplicate the pseudo-handle into a real thread handle.
    /// Note: Syscall numbers vary by Windows version. 0x3C is standard for Windows 10/11.
    pub unsafe fn get_real_thread_handle() -> Result<isize, i32> {
        let current_process: isize = -1;
        let current_thread: isize = -2;
        let mut target_handle: isize = 0;
        let status: i32;

        // NTSTATUS NtDuplicateObject(//HANDLE SourceProcessHandle, (rcx)
        //HANDLE SourceHandle,//HANDLE TargetProcessHandle, (r8)
        //PHANDLE TargetHandle,(r9)
        //ACCESS_MASK DesiredAccess,([rsp + 0x28]) -> 0
        //ULONG HandleAttributes,([rsp + 0x30]) -> 0
        //ULONG Options([rsp + 0x38]) -> 2 (DUPLICATE_SAME_ACCESS)
        // );
        unsafe {
            asm!(
            "sub rsp, 0x40",
            // Allocate shadow space + stack arguments
            "mov qword ptr [rsp + 0x20], 0", // DesiredAccess = 0
            "mov qword ptr [rsp + 0x28], 0", // HandleAttributes = 0
            "mov qword ptr [rsp + 0x30], 2", // Options = DUPLICATE_SAME_ACCESS
            "mov r10, rcx",// Windows syscall ABI requires r10 = rcx
            "mov eax, 0x3C",// Syscall ID for NtDuplicateObject (Win 10/11)
            "syscall",
            "add rsp, 0x40",// Restore stack
            in("rcx") current_process,
            in("rdx") current_thread,
            in("r8") current_process,
            in("r9") &mut target_handle,
            lateout("eax") status,
            out("r10") _,
            out("r11") _,
            options(nostack)
            );
        }

        if status == 0 {
            Ok(target_handle)
        } else {
            Err(status)
        }
    }
}

#[cfg(all(target_arch = "x86_64", any(target_os = "windows", target_os = "uefi")))]
#[repr(C)]
pub struct UnicodeString {
    pub length: u16,
    pub maximum_length: u16, // Total buffer size in bytes
    pub buffer: *mut u16,
    // Length in bytes (excluding null terminator)
}

#[cfg(all(target_arch = "x86_64", any(target_os = "windows", target_os = "uefi")))]
#[repr(C)]
pub struct UnicodeString {
    pub length: u16,
    pub maximum_length: u16, // Total buffer size in bytes
    pub buffer: *mut u16,
    // Length in bytes (excluding null terminator)
}

#[cfg(all(target_arch = "x86_64", any(target_os = "windows", target_os = "uefi")))]
const CURRENT_THREAD: isize = -2;
#[cfg(all(target_arch = "x86_64", any(target_os = "windows", target_os = "uefi")))]
const THREAD_NAME_INFORMATION: u32 = 0x26;

impl Thread {
    #[cfg(all(target_arch = "x86_64", any(target_os = "windows", target_os = "uefi")))]
    /// Sets the current thread's name using a UTF-16 slice.
    /// Note: Syscall IDs vary by Windows build (0x0D is common on Win 10/11).
    pub unsafe fn set_thread_name(utf16_name: &[u16]) -> Result<(), i32> {
        let byte_len = (utf16_name.len() * 2) as u16;
        let mut u_str = UnicodeString {
            length: byte_len,
            maximum_length: byte_len,
            buffer: utf16_name.as_ptr() as *mut u16,
        };

        let status: i32;
        unsafe {
            asm!(
            "mov r10, rcx",
            "mov eax, 0x0D", // SSN for NtSetInformationThread (Win 10/11)
            "syscall",
            in("rcx") CURRENT_THREAD,
            in("rdx") THREAD_NAME_INFORMATION,
            in("r8") &mut u_str as *mut UnicodeString,
            in("r9") core::mem::size_of::<UnicodeString>(),
            lateout("eax") status,
            out("r10") _,
            out("r11") _,
            options(nostack)

            )
        };

        if status == 0 { Ok(()) } else { Err(status) }
    }

    #[cfg(all(target_arch = "x86_64", any(target_os = "windows", target_os = "uefi")))]
    /// Queries the current thread's name into a caller-provided byte buffer.
    /// The buffer receives a UnicodeString header followed immediately by the UTF-16 characters.
    pub unsafe fn get_thread_name(raw_buf: &mut [u8]) -> Result<&[u16], i32> {
        let mut return_length: u32 = 0;
        let status: i32;

        // NTSTATUS NtQueryInformationThread(//HANDLE ThreadHandle,//THREADINFOCLASS ThreadInformationClass, (rdx)
        //PVOID ThreadInformation,(r8)
        //ULONG ThreadInformationLength,(r9)
        //PULONG ReturnLength([rsp + 0x28])
        // );
        unsafe {
            asm!(
            "sub rsp, 0x30", // 32-byte shadow space + 8-byte 5th arg + 8-byte alignment
            "mov [rsp + 0x20], {ret_len}",
            "mov r10, rcx",
            "mov eax, 0x25", // SSN for NtQueryInformationThread (Win 10/11)
            "syscall",
            "add rsp, 0x30",
            ret_len = in(reg) &mut return_length,
            in("rcx") CURRENT_THREAD,
            in("rdx") THREAD_NAME_INFORMATION,
            in("r8") raw_buf.as_mut_ptr(),
            in("r9") raw_buf.len() as u32,
            lateout("eax") status,
            out("r10") _,
            out("r11") _,

            options(nostack)

            );
        }

        if status == 0 {
            let u_str = unsafe { &*(raw_buf.as_ptr() as *const UnicodeString) };
            let char_count = (u_str.length / 2) as usize;
            Ok(unsafe { core::slice::from_raw_parts(u_str.buffer, char_count) })
        } else {
            Err(status)
        }
    }

    #[cfg(all(
        target_arch = "x86_64",
        not(any(target_os = "windows", target_os = "uefi"))
    ))]
    /// Sets the current thread's name (truncated to 15 bytes + null terminator).
    pub unsafe fn set_thread_name(name: &str) -> Result<(), isize> {
        use crate::stack_box;

        let mut buf = stack_box!(0u8, 16); // [0u8; 16];
        unsafe { buf.as_mut_ptr().copy_from(name.as_bytes().as_ptr(), 15) };

        let ret = syscall!(SyscallConstants::prctl, PR_SET_NAME as _, buf.as_ptr() as _);

        if ret == 0 { Ok(()) } else { Err(ret as _) }
    }

    #[cfg(all(
        target_arch = "x86_64",
        not(any(target_os = "windows", target_os = "uefi"))
    ))]
    /// Gets the current thread's name into a 16-byte buffer.
    pub unsafe fn get_thread_name(buf: &mut [u8]) -> Result<&str, isize> {
        let ret = syscall!(SyscallConstants::prctl, PR_GET_NAME as _, buf.as_ptr() as _);

        if ret == 0 {
            let len = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
            core::str::from_utf8(&buf[..len]).map_err(|_| -1)
        } else {
            Err(ret as _)
        }
    }
}

#[cfg(all(
    target_arch = "x86_64",
    not(any(target_os = "windows", target_os = "uefi"))
))]
const PR_SET_NAME: usize = 15;
#[cfg(all(
    target_arch = "x86_64",
    not(any(target_os = "windows", target_os = "uefi"))
))]
const PR_GET_NAME: usize = 16;
