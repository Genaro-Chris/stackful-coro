use core::{
    arch::{asm, naked_asm},
    ffi::c_void,
};

use crate::{
    allocate::init_pool,
    defer, entry,
    syscallconstants::SyscallConstants,
    tls::{tls_destroy, tls_init},
};

#[unsafe(no_mangle)]
extern "C" fn main_fn(argc: usize, argv: *const *mut u8, envp: *const *mut u8) -> usize {
    init_pool();
    apply_relocations(envp);
    tls_init();
    let _df = defer!(|| {
        tls_destroy();
    });
    entry(argc, argv, envp)
}


#[linkage = "weak"]
#[unsafe(naked)]
#[unsafe(no_mangle)]
extern "C" fn _start() -> ! {
    naked_asm!(
        "xor rbp, rbp",
        "mov rdi, [rsp]",
        "lea rsi, [rsp + 8]",
        "lea rdx, [rsi + rdi*8 + 8]",
        "and rsp, -16",
        "call {main_fn}",
        "mov rdi, rax",
        "call {quit}",
        main_fn = sym main_fn,
        quit = sym quit,
    );
}

#[cfg(not(test))]
#[lang = "eh_personality"]
extern "C" fn rust_eh_personality() {}

#[cfg(not(test))]
#[panic_handler]
fn panic(p: &core::panic::PanicInfo) -> ! {
    use crate::{thread::Thread, eprintln};

    let Some(loc) = p.location() else { quit(189) };

    let mut buf = [0u8; 16];
    let name = unsafe { Thread::get_thread_name(&mut buf) }.unwrap_or("thread");

    eprintln!(
        "thread '{}' ({}) panicked at {}:{}:{}",
        name,
        Thread::get_thread_id(),
        loc.file(),
        loc.line(),
        loc.column()
    );
    eprintln!("{}", p.message());

    quit(101) // rust binaries exit with status code 101
}

#[unsafe(no_mangle)]
unsafe extern "C" fn memset(ptr: *mut c_void, value: i32, size: usize) -> *mut c_void {
    unsafe {
        for i in 0..size {
            ptr.add(i).cast::<i32>().write(value);
        }
    }
    ptr
}

#[unsafe(no_mangle)]
unsafe extern "C" fn memcpy(dst: *mut c_void, src: *const c_void, size: usize) -> *mut c_void {
    unsafe {
        for i in 0..size {
            dst.add(i)
                .cast::<u8>()
                .write(src.add(i).cast::<u8>().read());
        }
    }
    dst
}

#[unsafe(no_mangle)]
unsafe extern "C" fn memmove(dst: *mut c_void, src: *const c_void, size: usize) -> *mut c_void {
    unsafe {
        if (dst as usize) < (src as usize) {
            for i in 0..size {
                dst.add(i)
                    .cast::<u8>()
                    .write(src.add(i).cast::<u8>().read());
            }
        } else {
            let mut i = size;
            while i != 0 {
                i -= 1;
                dst.add(i)
                    .cast::<u8>()
                    .write(src.add(i).cast::<u8>().read());
            }
        }
    }
    dst
}

#[unsafe(no_mangle)]
unsafe extern "C" fn strlen(s: *const i8) -> usize {
    unsafe {
        if s.is_null() {
            return 0;
        }

        let mut p = s;

        while *p != (b'\0' as i8) {
            p = p.add(1);
        }

        (p as usize) - (s as usize)
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn strnlen(s: *const i8, max_len: usize) -> usize {
    unsafe {
        if s.is_null() {
            return 0;
        }

        let mut p = s;

        while *p != (b'\0' as i8) && (p as usize) - (s as usize) < max_len {
            p = p.add(1);
        }

        (p as usize) - (s as usize)
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn memcmp(dest: *const c_void, src: *const c_void, size: usize) -> i32 {
    let mut i = 0usize;
    unsafe {
        while i < size {
            if dest.add(i).cast::<u8>().read() != src.add(i).cast::<u8>().read() {
                return (dest.add(i).cast::<u8>().read() as i32)
                    - (src.add(i).cast::<u8>().read() as i32);
            }
            i += 1;
        }
    }
    0
}

#[unsafe(no_mangle)]
unsafe extern "C" fn bcmp(dest: *const c_void, src: *const c_void, size: usize) -> i32 {
    unsafe { memcmp(dest, src, size) }
}

#[unsafe(no_mangle)]
extern "C" fn quit(status: usize) -> ! {
    unsafe {
        asm!(
            "syscall",
            in("rax") SyscallConstants::exit_group.bit(),
            in("rdi") status,
            options(noreturn)
        );
    }
}

#[repr(C)]
struct Elf64Phdr {
    p_type: u32,
    p_flags: u32,
    p_offset: u64,
    p_vaddr: u64,
    p_paddr: u64,
    p_filesz: u64,
    p_memsz: u64,
    p_align: u64,
}

#[repr(C)]
struct Elf64Rela {
    r_offset: u64,
    r_info: u64,
    r_addend: i64,
}

fn apply_relocations(envp: *const *mut u8) {
    unsafe {
        // 1. Walk past envp to find auxv
        let mut p = envp;
        while !(*p).is_null() {
            p = p.add(1);
        }
        let mut auxv = p.add(1) as *const usize;

        let mut at_phdr = 0usize;
        let mut at_phnum = 0usize;
        loop {
            let tag = *auxv;
            let val = *auxv.add(1);
            if tag == 0 {
                break;
            }
            if tag == 3 {
                at_phdr = val;
            } // AT_PHDR
            if tag == 5 {
                at_phnum = val;
            } // AT_PHNUM
            auxv = auxv.add(2);
        }
        if at_phdr == 0 {
            return;
        }

        // 2. Find load_base and PT_DYNAMIC from program headers
        let phdrs = core::slice::from_raw_parts(at_phdr as *const Elf64Phdr, at_phnum);
        let mut load_base = 0usize;
        let mut dyn_vaddr = 0usize;
        for ph in phdrs {
            if ph.p_type == 6 {
                // PT_PHDR
                load_base = at_phdr.wrapping_sub(ph.p_vaddr as usize);
            } else if ph.p_type == 2 {
                // PT_DYNAMIC
                dyn_vaddr = ph.p_vaddr as usize;
            }
        }

        // If dyn_vaddr is 0, there are no relocations to apply
        if dyn_vaddr == 0 {
            return;
        }

        // 3. Find DT_RELA and DT_RELASZ in the dynamic section
        let dyn_ptr = (load_base + dyn_vaddr) as *const usize;
        let mut rela_offset = 0usize;
        let mut rela_sz = 0usize;
        let mut i = 0;
        loop {
            let tag = *dyn_ptr.add(i);
            let val = *dyn_ptr.add(i + 1);
            if tag == 0 {
                break;
            }
            if tag == 7 {
                rela_offset = val;
            } // DT_RELA
            if tag == 8 {
                rela_sz = val;
            } // DT_RELASZ
            i += 2;
        }

        // 4. Apply R_X86_64_RELATIVE relocations: *target = load_base + addend
        let rela_ptr = (load_base + rela_offset) as *const Elf64Rela;
        let count = rela_sz / core::mem::size_of::<Elf64Rela>();
        let relas = core::slice::from_raw_parts(rela_ptr, count);
        for r in relas {
            if (r.r_info & 0xffffffff) as u32 == 8 {
                // R_X86_64_RELATIVE
                let target = (load_base + r.r_offset as usize) as *mut usize;
                *target = (load_base as i64 + r.r_addend) as usize;
            }
        }
    }
}
