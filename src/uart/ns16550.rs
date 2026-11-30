use core::ptr::{read_volatile, write_volatile};

use crate::config::{UART_BASE, UART_REG_IO_WIDTH, UART_REG_SHIFT};
use crate::timer;

const LSR_DATA_READY: u8 = 1 << 0;
const LSR_THRE: u8 = 1 << 5;
const LSR_TEMT: u8 = 1 << 6;

#[inline]
fn read_reg(index: usize) -> u8 {
    let addr = UART_BASE + (index << UART_REG_SHIFT);
    unsafe {
        if UART_REG_IO_WIDTH == 4 {
            read_volatile(addr as *const u32) as u8
        } else {
            read_volatile(addr as *const u8)
        }
    }
}

#[inline]
fn write_reg(index: usize, val: u8) {
    let addr = UART_BASE + (index << UART_REG_SHIFT);
    unsafe {
        if UART_REG_IO_WIDTH == 4 {
            write_volatile(addr as *mut u32, u32::from(val));
        } else {
            write_volatile(addr as *mut u8, val);
        }
    }
}

#[inline]
pub fn init() {}

pub fn put_byte(b: u8) {
    while (read_reg(5) & LSR_THRE) == 0 {
        core::hint::spin_loop();
    }
    write_reg(0, b);
}

#[inline]
pub fn try_get_byte() -> Option<u8> {
    if (read_reg(5) & LSR_DATA_READY) != 0 {
        Some(read_reg(0))
    } else {
        None
    }
}

pub fn flush_tx(max_ticks: u64) {
    let start = timer::now();
    while (read_reg(5) & LSR_TEMT) == 0 {
        if timer::now().wrapping_sub(start) >= max_ticks {
            break;
        }
        core::hint::spin_loop();
    }
}
