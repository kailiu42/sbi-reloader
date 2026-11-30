use core::arch::asm;

use crate::config::{MTIME_ADDR, TIMEBASE_HZ, TIMER_KIND, TimerKind};

#[inline]
pub fn now() -> u64 {
    match TIMER_KIND {
        TimerKind::Rdtime => {
            let t: u64;
            unsafe {
                asm!("csrr {}, time", out(reg) t, options(nomem, nostack));
            }
            t
        }
        TimerKind::MtimeMmio => unsafe { core::ptr::read_volatile(MTIME_ADDR as *const u64) },
    }
}

#[inline]
pub const fn ms_to_ticks(ms: u64) -> u64 {
    TIMEBASE_HZ.saturating_mul(ms) / 1000
}
