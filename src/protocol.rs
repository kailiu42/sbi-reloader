use crate::config::TIMEBASE_HZ;
use crate::uart;

pub const MAGIC: u32 = 0x5342_494C; // "SBIL" little-endian
pub const CHUNK_SIZE: usize = 4096;
const ACK: u8 = b'A';
const NAK: u8 = b'N';
const MAX_CHUNK_RETRIES: usize = 8;

pub fn crc32_update(mut crc: u32, data: &[u8]) -> u32 {
    crc = !crc;
    for &byte in data {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

pub fn crc32(data: &[u8]) -> u32 {
    crc32_update(0, data)
}

fn read_exact(buf: &mut [u8], byte_timeout_ticks: u64) -> bool {
    for slot in buf.iter_mut() {
        let Some(b) = uart::get_byte_timeout(byte_timeout_ticks) else {
            return false;
        };
        *slot = b;
    }
    true
}

fn read_u16_le(byte_timeout_ticks: u64) -> Option<u16> {
    let mut buf = [0u8; 2];
    if read_exact(&mut buf, byte_timeout_ticks) {
        Some(u16::from_le_bytes(buf))
    } else {
        None
    }
}

fn read_u32_le(byte_timeout_ticks: u64) -> Option<u32> {
    let mut buf = [0u8; 4];
    if read_exact(&mut buf, byte_timeout_ticks) {
        Some(u32::from_le_bytes(buf))
    } else {
        None
    }
}

/// Writes `src` into physical memory starting at `dst_addr` without forming
/// Rust references/pointers (safe when `dst_addr == 0`).
pub unsafe fn write_phys_bytes(dst_addr: usize, src: &[u8]) {
    if src.is_empty() {
        return;
    }
    let mut i = 0usize;
    let len = src.len();
    let ptr = src.as_ptr();
    while i < len {
        let b = unsafe { *ptr.add(i) };
        let addr = dst_addr + i;
        unsafe {
            core::arch::asm!(
                "sb {val}, 0({addr})",
                val = in(reg) b,
                addr = in(reg) addr,
                options(nostack),
            );
        }
        i += 1;
    }
}

/// Computes IEEE CRC32 directly over physical memory `[addr .. addr + len)`
/// without forming Rust slices (safe when `addr == 0`).
unsafe fn crc32_phys(addr: usize, len: usize) -> u32 {
    let mut crc = !0u32;
    let mut i = 0usize;
    while i < len {
        let b: u8;
        let cur = addr + i;
        unsafe {
            core::arch::asm!(
                "lbu {val}, 0({addr})",
                val = out(reg) b,
                addr = in(reg) cur,
                options(nostack),
            );
        }
        crc ^= u32::from(b);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
        i += 1;
    }
    !crc
}

pub fn receive_image(dst_addr: usize, max_len: usize) -> Result<usize, &'static str> {
    let hdr_timeout = TIMEBASE_HZ * 10;
    let byte_timeout = TIMEBASE_HZ * 2;
    let quiet_ticks = TIMEBASE_HZ / 20; // 50ms
    let max_drain_ticks = TIMEBASE_HZ / 2; // 500ms

    while uart::try_get_byte().is_some() {}
    uart::puts("UPLOAD_READY\r\n");

    let mut hdr = [0u8; 12];
    if !read_exact(&mut hdr, hdr_timeout) {
        uart::puts("HDR_ERR\r\n");
        return Err("header timeout");
    }

    let magic = u32::from_le_bytes([hdr[0], hdr[1], hdr[2], hdr[3]]);
    let total_len = u32::from_le_bytes([hdr[4], hdr[5], hdr[6], hdr[7]]) as usize;
    let expected_crc = u32::from_le_bytes([hdr[8], hdr[9], hdr[10], hdr[11]]);

    if magic != MAGIC || total_len == 0 || total_len > max_len {
        uart::puts("HDR_ERR\r\n");
        return Err("invalid header magic or length");
    }
    uart::puts("HDR_OK\r\n");

    let mut buf = [0u8; CHUNK_SIZE];
    let mut offset = 0usize;
    let mut expected_seq = 0u16;

    while offset < total_len {
        let remaining = total_len - offset;
        let max_chunk = remaining.min(CHUNK_SIZE);
        let mut accepted = false;

        for _ in 0..MAX_CHUNK_RETRIES {
            let Some(seq) = read_u16_le(byte_timeout) else {
                uart::drain_quiet(quiet_ticks, max_drain_ticks);
                uart::put_byte(NAK);
                continue;
            };
            let Some(len_u16) = read_u16_le(byte_timeout) else {
                uart::drain_quiet(quiet_ticks, max_drain_ticks);
                uart::put_byte(NAK);
                continue;
            };
            let chunk_len = len_u16 as usize;
            if seq != expected_seq || chunk_len == 0 || chunk_len > max_chunk {
                uart::drain_quiet(quiet_ticks, max_drain_ticks);
                uart::put_byte(NAK);
                continue;
            }
            if !read_exact(&mut buf[..chunk_len], byte_timeout) {
                uart::drain_quiet(quiet_ticks, max_drain_ticks);
                uart::put_byte(NAK);
                continue;
            }
            let Some(chunk_crc) = read_u32_le(byte_timeout) else {
                uart::drain_quiet(quiet_ticks, max_drain_ticks);
                uart::put_byte(NAK);
                continue;
            };

            if crc32(&buf[..chunk_len]) != chunk_crc {
                uart::drain_quiet(quiet_ticks, max_drain_ticks);
                uart::put_byte(NAK);
                continue;
            }

            unsafe { write_phys_bytes(dst_addr + offset, &buf[..chunk_len]) };
            uart::put_byte(ACK);
            offset += chunk_len;
            expected_seq = expected_seq.wrapping_add(1);
            accepted = true;
            break;
        }

        if !accepted {
            return Err("chunk retries exhausted");
        }
    }

    let actual_crc = unsafe { crc32_phys(dst_addr, total_len) };
    if actual_crc != expected_crc {
        uart::puts("CRC_ERR\r\n");
        return Err("full crc mismatch");
    }
    uart::puts("CRC_OK\r\n");
    Ok(total_len)
}
