use core::arch::asm;
use core::ptr::{read_volatile, write_volatile};

use crate::config::{UART_BASE, UART_REG_WIDTH_32};

const LSR_DATA_READY: u8 = 1 << 0;
const LSR_THRE: u8 = 1 << 5;
const LSR_TEMT: u8 = 1 << 6;

#[inline]
pub fn rdtime() -> u64 {
    let t: u64;
    unsafe {
        asm!("csrr {}, time", out(reg) t, options(nomem, nostack));
    }
    t
}

#[inline]
fn read_reg(index: usize) -> u8 {
    unsafe {
        if UART_REG_WIDTH_32 {
            read_volatile((UART_BASE + index * 4) as *const u32) as u8
        } else {
            read_volatile((UART_BASE + index) as *const u8)
        }
    }
}

#[inline]
fn write_reg(index: usize, val: u8) {
    unsafe {
        if UART_REG_WIDTH_32 {
            write_volatile((UART_BASE + index * 4) as *mut u32, u32::from(val));
        } else {
            write_volatile((UART_BASE + index) as *mut u8, val);
        }
    }
}

pub fn put_byte(b: u8) {
    while (read_reg(5) & LSR_THRE) == 0 {
        core::hint::spin_loop();
    }
    write_reg(0, b);
}

pub fn puts(s: &str) {
    for &b in s.as_bytes() {
        put_byte(b);
    }
}

pub fn flush_tx(max_ticks: u64) {
    let start = rdtime();
    while (read_reg(5) & LSR_TEMT) == 0 {
        if rdtime().wrapping_sub(start) >= max_ticks {
            break;
        }
        core::hint::spin_loop();
    }
}

pub fn put_hex(val: usize) {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    puts("0x");
    let mut started = false;
    let mut shift = (usize::BITS as usize) - 4;
    loop {
        let nibble = (val >> shift) & 0xf;
        if nibble != 0 || started || shift == 0 {
            started = true;
            put_byte(HEX[nibble]);
        }
        if shift == 0 {
            break;
        }
        shift -= 4;
    }
}

pub fn put_dec(mut val: u64) {
    let mut buf = [0u8; 20];
    let mut len = 0;
    if val == 0 {
        put_byte(b'0');
        return;
    }
    while val > 0 {
        buf[len] = b'0' + (val % 10) as u8;
        val /= 10;
        len += 1;
    }
    while len > 0 {
        len -= 1;
        put_byte(buf[len]);
    }
}

#[inline]
pub fn try_get_byte() -> Option<u8> {
    if (read_reg(5) & LSR_DATA_READY) != 0 {
        Some(read_reg(0))
    } else {
        None
    }
}

pub fn get_byte_timeout(timeout_ticks: u64) -> Option<u8> {
    let start = rdtime();
    loop {
        if let Some(b) = try_get_byte() {
            return Some(b);
        }
        if rdtime().wrapping_sub(start) >= timeout_ticks {
            return None;
        }
        core::hint::spin_loop();
    }
}

pub fn drain_quiet(quiet_ticks: u64, max_ticks: u64) {
    let overall_start = rdtime();
    let mut last_rx = overall_start;
    loop {
        let now = rdtime();
        if try_get_byte().is_some() {
            last_rx = now;
        } else if now.wrapping_sub(last_rx) >= quiet_ticks {
            break;
        }
        if now.wrapping_sub(overall_start) >= max_ticks {
            break;
        }
        core::hint::spin_loop();
    }
}
