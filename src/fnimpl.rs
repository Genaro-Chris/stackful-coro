use core::{
    mem::{ManuallyDrop, MaybeUninit},
    ptr::NonNull,
};

union Data<T> {
    value: ManuallyDrop<MaybeUninit<T>>,
    stack: ManuallyDrop<NonNull<[u8]>>,
}

enum Tag {
    V,
    S,
}

struct Storage<T> {
    data: Data<T>,
    tag: Tag,
}

impl<T> Storage<T> {
    const fn new(v: T) -> Self {
        Self {
            data: Data {
                value: ManuallyDrop::new(MaybeUninit::new(v)),
            },
            tag: Tag::V,
        }
    }

    const fn uninit() -> Self {
        Self {
            data: Data {
                value: ManuallyDrop::new(MaybeUninit::uninit()),
            },
            tag: Tag::V,
        }
    }

    fn as_ptr(&self) -> *const T {
        unsafe {
            match self.tag {
                Tag::V => self.data.value.as_ptr(),
                Tag::S => self.data.stack.as_ptr().cast(),
            }
        }
    }
}

struct FnHolder<F> {
    fn_data: Storage<F>,
}

impl<F> FnHolder<F> {
    pub const fn new(f: F) -> Self {
        Self {
            fn_data: Storage::new(f),
        }
    }

    pub const fn uninit() -> Self {
        Self {
            fn_data: Storage::uninit(),
        }
    }

    fn new_with<U>(val: U) -> Self {
        let res = Self::uninit();
        unsafe { res.as_ptr::<U>().cast_mut().write(val) };
        res
    }

    pub fn as_ptr<T>(&self) -> *const T {
        self.fn_data.as_ptr().cast()
    }
}

pub struct FnImpl<F, A = (), R = ()> {
    storage: FnHolder<F>,
    fptr: fn(*const (), A) -> R,
}

fn call<F, A, R>(data: *const (), arg: A) -> R
where
    F: FnOnce(A) -> R,
{
    unsafe { (data.cast::<F>().read())(arg) }
}

impl<A, R, F: FnOnce(A) -> R> FnImpl<F, A, R> {
    pub const fn new(f: F) -> Self {
        Self {
            storage: FnHolder::new(f),
            fptr: call::<F, A, R>,
        }
    }
}

impl<F, A, R> FnImpl<F, A, R> {
    pub(crate) fn call_func(&self, args: A) -> R {
        (self.fptr)(self.storage.as_ptr(), args)
    }
}

impl<A, R, F: FnOnce(A) -> R> FnImpl<F, A, R> {
    pub fn from<Func: FnOnce(A) -> R>(f: Func) -> Self {
        Self {
            storage: FnHolder::new_with(f),
            fptr: call::<Func, A, R>,
        }
    }
}
