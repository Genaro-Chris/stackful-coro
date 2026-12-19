use core::time::Duration;

use crate::futex::{FutexFlags, futex_wait_for};

pub fn sleep(duration: Duration) {
    let mut comparison = 1;
    futex_wait_for(
        &mut comparison,
        1,
        FutexFlags::WAIT | FutexFlags::PRIVATE_FLAG,
        0,
        duration,
    );
}
