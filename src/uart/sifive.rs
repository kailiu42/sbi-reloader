use core::ptr::{read_volatile, write_volatile};

use crate::config::UART_BASE;
use crate::timer;

const TXDATA_OFFSET: usize = 0x00;
const RXDATA_OFFSET: usize = 0x04;
const TXCTRL_OFFSET: usize = 0x08;
const RXCTRL_OFFSET: usize = 0x0c;

const FIFO_FLAG: u32 = 1 << 31;
const CTRL_EN: u32 = 1 << 0;

#[inline]
fn reg_ptr(offset: usize) -> *mut u32 {
    (UART_BASE + offset) as *mut u32
}

pub fn init() {
    unsafe {
        let txctrl = read_volatile(reg_ptr(TXCTRL_OFFSET));
        write_volatile(reg_ptr(TXCTRL_OFFSET), txctrl | CTRL_EN);
        let rxctrl = read_volatile(reg_ptr(RXCTRL_OFFSET));
        write_volatile(reg_ptr(RXCTRL_OFFSET), rxctrl | CTRL_EN);
    }
}

pub fn put_byte(b: u8) {
    unsafe {
        while (read_volatile(reg_ptr(TXDATA_OFFSET)) & FIFO_FLAG) != 0 {
            core::hint::spin_loop();
        }
        write_volatile(reg_ptr(TXDATA_OFFSET), u32::from(b));
    }
}

#[inline]
pub fn try_get_byte() -> Option<u8> {
    let val = unsafe { read_volatile(reg_ptr(RXDATA_OFFSET)) };
    if (val & FIFO_FLAG) == 0 {
        Some(val as u8)
    } else {
        None
    }
}

pub fn flush_tx(max_ticks: u64) {
    let start = timer::now();
    while (unsafe { read_volatile(reg_ptr(TXDATA_OFFSET)) } & FIFO_FLAG) != 0 {
        if timer::now().wrapping_sub(start) >= max_ticks {
            break;
        }
        core::hint::spin_loop();
    }
}
