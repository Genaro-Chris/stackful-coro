#![allow(ptr_to_integer_transmute_in_consts)]

use core::{
    mem::transmute,
    ptr::{without_provenance_mut, null_mut},
};

use crate::mem::{MapFlags, ProtFlags, mmap};

const POOL_SIZE: usize = 2 * 1024 * 1024 * 1024;

static mut POOL_START: *mut u8 = null_mut();
static mut POOL_CURRENT: *mut u8 = null_mut();
static mut POOL_END: *mut u8 = null_mut();

#[repr(C)]
struct Block {
    size: usize,
    next: *mut Block,
    is_free: bool,
}

static mut FREE_LIST: *mut Block = null_mut();

pub(crate) fn init_pool() {
    unsafe {
        if !POOL_START.is_null() {
            return;
        }

        POOL_START = mmap(
            POOL_SIZE,
            ProtFlags::READ | ProtFlags::WRITE,
            MapFlags::ANONYMOUS | MapFlags::PRIVATE,
        )
        .cast();
        POOL_CURRENT = POOL_START;
        POOL_END = POOL_START.add(POOL_SIZE);
    }
}

const unsafe fn block_split(block_ptr: *mut Block, requested_size: usize) {
    unsafe {
        let leftover =
            transmute::<*mut Block, *mut u8>(block_ptr).add(size_of::<Block>() + requested_size);
        let leftover_ptr: *mut Block = transmute(leftover);
        let original_size = (*block_ptr).size;
        let old_next = (*block_ptr).next;

        (*block_ptr).size = requested_size;
        (*block_ptr).is_free = false;

        (*leftover_ptr).size = original_size - requested_size - size_of::<Block>();
        (*leftover_ptr).is_free = true;
        (*leftover_ptr).next = old_next;
        (*block_ptr).next = leftover_ptr;
    }
}

const unsafe fn __mymalloc(size: usize) -> *mut u8 {
    unsafe {
        let aligned_size = (size + size_of::<usize>() - 1) & !(size_of::<usize>() - 1);
        let total_size = size_of::<Block>() + aligned_size;

        let mut current = FREE_LIST;
        while !current.is_null() && !(((*current).is_free) && ((*current).size >= aligned_size)) {
            current = (*current).next;
        }

        if !current.is_null() {
            if (*current).size >= aligned_size + size_of::<Block>() + size_of::<usize>() {
                block_split(current, aligned_size);
            } else {
                (*current).is_free = false;
            }
            return transmute::<*mut Block, *mut u8>(current).add(size_of::<Block>());
        }

        let meta: *mut Block = transmute(POOL_CURRENT);
        POOL_CURRENT = POOL_CURRENT.add(total_size);
        (*meta).size = aligned_size;
        (*meta).is_free = false;

        if FREE_LIST.is_null()
            || transmute::<*mut Block, usize>(meta) < transmute::<*mut Block, usize>(FREE_LIST)
        {
            (*meta).next = FREE_LIST;
            FREE_LIST = meta;
        } else {
            let mut insert_pos = FREE_LIST;
            while !(*insert_pos).next.is_null()
                && transmute::<*mut Block, usize>((*insert_pos).next)
                    < transmute::<*mut Block, usize>(meta)
            {
                insert_pos = (*insert_pos).next;
            }
            (*meta).next = (*insert_pos).next;
            (*insert_pos).next = meta;
        }

        transmute::<*mut Block, *mut u8>(meta).add(size_of::<Block>())
    }
}

const unsafe fn coalesce(ptr: *mut Block) {
    unsafe {
        if !(*ptr).next.is_null()
            && (*(*ptr).next).is_free
            && (transmute::<*mut Block, usize>(ptr) + size_of::<Block>() + (*ptr).size
                == transmute::<*mut Block, usize>((*ptr).next))
        {
            (*ptr).size += size_of::<Block>() + (*(*ptr).next).size;
            (*ptr).next = (*(*ptr).next).next;
        }

        let mut current = FREE_LIST;
        while !current.is_null()
            && transmute::<*mut Block, usize>((*current).next)
                != transmute::<*mut Block, usize>(ptr)
        {
            current = (*current).next;
        }

        if !current.is_null()
            && transmute::<*mut Block, usize>((*current).next)
                == transmute::<*mut Block, usize>(ptr)
            && (*current).is_free
            && (transmute::<*mut Block, usize>(current) + size_of::<Block>() + (*current).size
                == transmute::<*mut Block, usize>(ptr))
        {
            (*current).size += size_of::<Block>() + (*ptr).size;
            (*current).next = (*ptr).next;
        }
    }
}

pub(crate) fn mymalloc(size: usize, alignment: usize) -> *mut u8 {
    unsafe {
        if size == 0 && alignment == 0 {
            return null_mut();
        }

        init_pool();

        let v_ptr = __mymalloc(size + alignment + size_of::<usize>());
        if v_ptr.is_null() {
            return null_mut();
        }

        let mut addr = v_ptr as usize;
        addr += size_of::<usize>();
        let offset = alignment - (addr % alignment);
        addr += offset;

        let storage: *mut usize = without_provenance_mut(addr - size_of::<usize>());
        storage.write(offset + size_of::<usize>());
        without_provenance_mut(addr)
    }
}

const unsafe fn is_in_pool(ptr: *mut u8) -> bool {
    unsafe {
        !ptr.is_null()
            && transmute::<*mut u8, usize>(POOL_START) <= transmute::<*mut u8, usize>(ptr)
            && transmute::<*mut u8, usize>(ptr) < transmute::<*mut u8, usize>(POOL_END)
    }
}

pub(crate) const fn myfree(ptr: *mut u8) {
    unsafe {
        if !is_in_pool(ptr) {
            return;
        }

        let offset: *mut usize =
            without_provenance_mut(transmute::<*mut u8, usize>(ptr) - size_of::<usize>());
        let original: *mut u8 =
            without_provenance_mut(transmute::<*mut u8, usize>(ptr) - offset.read());
        let meta = transmute::<*mut u8, *mut Block>(original).sub(1);

        (*meta).is_free = true;
        coalesce(meta);
    }
}
