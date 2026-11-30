#[allow(dead_code)]
mod ns16550;
#[allow(dead_code)]
mod sifive;

use crate::config::{UART_KIND, UartKind};
use crate::timer;

pub fn init() {
    match UART_KIND {
        UartKind::Ns16550 => ns16550::init(),
        UartKind::SiFive => sifive::init(),
    }
}

pub fn put_byte(b: u8) {
    match UART_KIND {
        UartKind::Ns16550 => ns16550::put_byte(b),
        UartKind::SiFive => sifive::put_byte(b),
    }
}

pub fn puts(s: &str) {
    for &b in s.as_bytes() {
        put_byte(b);
    }
}

pub fn flush_tx(max_ticks: u64) {
    match UART_KIND {
        UartKind::Ns16550 => ns16550::flush_tx(max_ticks),
        UartKind::SiFive => sifive::flush_tx(max_ticks),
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
    match UART_KIND {
        UartKind::Ns16550 => ns16550::try_get_byte(),
        UartKind::SiFive => sifive::try_get_byte(),
    }
}

pub fn get_byte_timeout(timeout_ticks: u64) -> Option<u8> {
    let start = timer::now();
    loop {
        if let Some(b) = try_get_byte() {
            return Some(b);
        }
        if timer::now().wrapping_sub(start) >= timeout_ticks {
            return None;
        }
        core::hint::spin_loop();
    }
}

pub fn drain_quiet(quiet_ticks: u64, max_ticks: u64) {
    let overall_start = timer::now();
    let mut last_rx = overall_start;
    loop {
        let now = timer::now();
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
