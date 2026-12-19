use core::{
    cell::UnsafeCell,
    mem::ManuallyDrop,
    ops::{Deref, DerefMut},
    panic::{RefUnwindSafe, UnwindSafe},
    sync::atomic::{AtomicI8, Ordering},
};

union Data<T, F> {
    value: ManuallyDrop<T>,
    f: ManuallyDrop<F>,
}

const EMPTY: i8 = 0;
const INITIALIZING: i8 = 1;
const INITIALIZED: i8 = 2;

pub struct ConstLazyLock<T, F = fn() -> T> {
    once: AtomicI8,
    data: UnsafeCell<Data<T, F>>,
}

impl<T, F: FnOnce() -> T> ConstLazyLock<T, F> {
    pub const fn new(f: F) -> ConstLazyLock<T, F> {
        ConstLazyLock {
            once: AtomicI8::new(EMPTY),
            data: UnsafeCell::new(Data {
                f: ManuallyDrop::new(f),
            }),
        }
    }

    fn force(this: &ConstLazyLock<T, F>) -> &T {
        unsafe {
            let mut state = this.once.load(Ordering::SeqCst);

            if state == EMPTY {
                this.once.store(INITIALIZING, Ordering::Release);
                let data = &mut *this.data.get();
                let f = ManuallyDrop::take(&mut data.f);
                let value = f();
                data.value = ManuallyDrop::new(value);
                this.once.store(INITIALIZED, Ordering::SeqCst);

                return ConstLazyLock::get_unchecked(this);
            } else if state == INITIALIZED {
                return ConstLazyLock::get_unchecked(this);
            }

            while state != INITIALIZED {
                match state {
                    EMPTY => {
                        panic!("Cannot be empty here")
                    }
                    INITIALIZING => {
                        state = this.once.load(Ordering::SeqCst);

                    }
                    INITIALIZED => {
                        break;
                    }
                    _ => {
                        panic!("Something wrong happened")
                    }
                }
            }

            ConstLazyLock::get_unchecked(this)
        }
    }

    fn force_mut(this: &mut ConstLazyLock<T, F>) -> &mut T {
        unsafe {
            let mut state = this.once.load(Ordering::SeqCst);

            if state == EMPTY {
                this.once.store(INITIALIZING, Ordering::Release);
                let data = &mut *this.data.get();
                let f = ManuallyDrop::take(&mut data.f);
                let value = f();
                data.value = ManuallyDrop::new(value);
                this.once.store(INITIALIZED, Ordering::SeqCst);

                return ConstLazyLock::get_mut_unchecked(this);
            } else if state == INITIALIZED {
                return ConstLazyLock::get_mut_unchecked(this);
            }

            while state != INITIALIZED {
                match state {
                    EMPTY => {
                        this.once.store(INITIALIZING, Ordering::Release);
                        let data = &mut *this.data.get();
                        let f = ManuallyDrop::take(&mut data.f);
                        let value = f();
                        data.value = ManuallyDrop::new(value);
                        this.once.store(INITIALIZED, Ordering::SeqCst);
                        break;
                    }
                    INITIALIZING => {
                        state = this.once.load(Ordering::SeqCst);
                    }
                    INITIALIZED => {
                        break;
                    }
                    _ => {
                        panic!()
                    }
                }
            }

            ConstLazyLock::get_mut_unchecked(this)
        }
    }

    pub unsafe fn get_unchecked(this: &ConstLazyLock<T, F>) -> &T {
        debug_assert!(this.once.load(Ordering::SeqCst) > 0);
        unsafe { &(*this.data.get()).value }
    }

    pub unsafe fn get_mut_unchecked(this: &mut ConstLazyLock<T, F>) -> &mut T {
        debug_assert!(this.once.load(Ordering::SeqCst) > 0);
        unsafe { &mut this.data.get_mut().value }
    }
}

impl<T, F: FnOnce() -> T> Deref for ConstLazyLock<T, F> {
    type Target = T;

    fn deref(&self) -> &Self::Target {
        ConstLazyLock::force(self)
    }
}

impl<T, F: FnOnce() -> T> DerefMut for ConstLazyLock<T, F> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        ConstLazyLock::force_mut(self)
    }
}

unsafe impl<T:  Send, F: Send> Send for ConstLazyLock<T, F> {}
unsafe impl<T: Sync + Send, F: Send> Sync for ConstLazyLock<T, F> {}
// auto-derived `Send` impl is OK.

impl<T: RefUnwindSafe + UnwindSafe, F: UnwindSafe> RefUnwindSafe for ConstLazyLock<T, F> {}
impl<T: UnwindSafe, F: UnwindSafe> UnwindSafe for ConstLazyLock<T, F> {}

impl<T, F> Drop for ConstLazyLock<T, F> {
    fn drop(&mut self) {
        unsafe {
            let val = self.once.load(Ordering::Acquire);
            if val == EMPTY {
                ManuallyDrop::drop(&mut self.data.get_mut().f);
            } else if val == INITIALIZING {
            } else if val == INITIALIZED {
                ManuallyDrop::drop(&mut self.data.get_mut().value);
            }
        }
    }
}
