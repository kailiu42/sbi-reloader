use core::arch::asm;

use crate::config::{CACHE_FLUSH, CACHE_LINE_SIZE, CacheFlush};

pub fn flush_dcache_range(start: usize, len: usize) {
    if len == 0 {
        return;
    }
    let mask = !(CACHE_LINE_SIZE - 1);
    let mut addr = start & mask;
    let end = start.saturating_add(len);

    match CACHE_FLUSH {
        CacheFlush::None => {}
        CacheFlush::THead => {
            let mvendorid: usize;
            unsafe {
                asm!("csrr {}, mvendorid", out(reg) mvendorid, options(nomem, nostack));
            }
            if mvendorid == 0x5b7 {
                while addr < end {
                    unsafe {
                        asm!(
                            ".word 0x0275000b", // th.dcache.civa a0
                            in("a0") addr,
                            options(nostack),
                        );
                    }
                    addr = addr.saturating_add(CACHE_LINE_SIZE);
                }
                unsafe {
                    asm!(".word 0x01b0000b", options(nostack)); // th.sync.is
                }
            }
        }
        CacheFlush::Zicbom => {
            while addr < end {
                unsafe {
                    asm!(
                        ".word 0x0015200f", // cbo.clean (a0)
                        in("a0") addr,
                        options(nostack),
                    );
                }
                addr = addr.saturating_add(CACHE_LINE_SIZE);
            }
        }
    }

    unsafe {
        asm!("fence rw, rw", options(nostack));
    }
}
