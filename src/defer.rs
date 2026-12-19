use crate::fnimpl::FnImpl;

pub struct Defer<T, F: FnOnce(T)> {
    arg: Option<T>,
    func: FnImpl<F, T>,
}

impl<T, F: FnOnce(T)> Defer<T, F> {
    pub fn new(arg: T, func: F) -> Self {
        Self {
            arg: Some(arg),
            func: FnImpl::new(func),
        }
    }
}

impl<T, F: FnOnce(T)> Drop for Defer<T, F> {
    fn drop(&mut self) {
        let Some(arg) = self.arg.take() else {
            return;
        };
        self.func.call_func(arg);
    }
}

#[macro_export]
macro_rules! defer {

    ($($args:expr),* ; |$($param:pat_param),*| $body:expr) => {
        { $crate::defer::Defer::new(($($args),*), |$($param),*| $body) }
    };

    ($($args:expr),* ; move |$($param:pat_param),*| $body:expr) => {
        { $crate::defer::Defer::new(($($args),*), move |$($param),*| $body) }
    };

    (|| $body: expr) => {
        { $crate::defer::Defer::new((), |_| $body) }
    };

    (move || $body: expr) => {
        { $crate::defer::Defer::new((), move |_| $body) }
    };
}
