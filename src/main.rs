#![no_std]
#![no_main]

mod config;
mod protocol;
mod uart;

use core::arch::{asm, global_asm};
use core::panic::PanicInfo;
use core::sync::atomic::{AtomicU32, Ordering};

use config::{COUNTDOWN_SECS, EXPECTED_HARTS, MAX_SBI_SIZE, TARGET_BASE, TIMEBASE_HZ};

global_asm!(
    include_str!("entry.S"),
    HIGH_BASE = const config::HIGH_BASE,
    TARGET_BASE = const config::TARGET_BASE,
);

#[unsafe(no_mangle)]
pub static ARRIVED_HIGH: AtomicU32 = AtomicU32::new(0);

#[unsafe(no_mangle)]
pub static GO_TARGET: AtomicU32 = AtomicU32::new(0);

static FALLBACK_SBI: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/fallback_sbi.bin"));

fn flush_dcache_range(start: usize, len: usize) {
    if len == 0 {
        return;
    }
    let mvendorid: usize;
    unsafe {
        asm!("csrr {}, mvendorid", out(reg) mvendorid, options(nomem, nostack));
    }
    if mvendorid == 0x5b7 {
        let mut addr = start & !63usize;
        let end = start.saturating_add(len);
        while addr < end {
            unsafe {
                asm!(
                    ".word 0x0275000b", // th.dcache.civa a0
                    in("a0") addr,
                    options(nostack),
                );
            }
            addr = addr.saturating_add(64);
        }
        unsafe {
            asm!(".word 0x01b0000b", options(nostack)); // th.sync.is
        }
    }
    unsafe {
        asm!("fence rw, rw", options(nostack));
    }
}

fn wait_for_harts() -> u32 {
    let start = uart::rdtime();
    let timeout = TIMEBASE_HZ / 2;
    loop {
        let arrived = ARRIVED_HIGH.load(Ordering::Acquire);
        if arrived >= EXPECTED_HARTS {
            return arrived;
        }
        if uart::rdtime().wrapping_sub(start) >= timeout {
            return ARRIVED_HIGH.load(Ordering::Acquire);
        }
        core::hint::spin_loop();
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn rust_main(hart_id: usize, dtb: usize, dyn_info: usize) {
    let arrived = wait_for_harts();

    uart::puts("\r\n[SBI-RELOADER] hart=");
    uart::put_dec(hart_id as u64);
    uart::puts(" arrived=");
    uart::put_dec(u64::from(arrived));
    uart::puts("/");
    uart::put_dec(u64::from(EXPECTED_HARTS));
    uart::puts(" dtb=");
    uart::put_hex(dtb);
    uart::puts(" dyn=");
    uart::put_hex(dyn_info);
    uart::puts("\r\n");

    let boot_len = loop {
        uart::puts("[SBI-RELOADER] Send 'R' within ");
        uart::put_dec(COUNTDOWN_SECS);
        uart::puts("s for UART upload, else fallback (");
        uart::put_dec(FALLBACK_SBI.len() as u64);
        uart::puts(" bytes)...\r\n");

        let start = uart::rdtime();
        let timeout = COUNTDOWN_SECS * TIMEBASE_HZ;
        let mut upload_requested = false;
        while uart::rdtime().wrapping_sub(start) < timeout {
            if let Some(b) = uart::try_get_byte()
                && (b == b'R' || b == b'r')
            {
                upload_requested = true;
                break;
            }
            core::hint::spin_loop();
        }

        if upload_requested {
            match protocol::receive_image(TARGET_BASE, MAX_SBI_SIZE) {
                Ok(len) => {
                    uart::puts("[SBI-RELOADER] Booting uploaded image (");
                    uart::put_dec(len as u64);
                    uart::puts(" bytes) at ");
                    uart::put_hex(TARGET_BASE);
                    uart::puts("...\r\n");
                    break len;
                }
                Err(msg) => {
                    uart::puts("[SBI-RELOADER] Upload failed: ");
                    uart::puts(msg);
                    uart::puts("; retrying prompt...\r\n");
                    continue;
                }
            }
        } else if !FALLBACK_SBI.is_empty() && FALLBACK_SBI.len() <= MAX_SBI_SIZE {
            let len = FALLBACK_SBI.len();
            unsafe { protocol::write_phys_bytes(TARGET_BASE, FALLBACK_SBI) };
            uart::puts("[SBI-RELOADER] Booting fallback SBI (");
            uart::put_dec(len as u64);
            uart::puts(" bytes) at ");
            uart::put_hex(TARGET_BASE);
            uart::puts("...\r\n");
            break len;
        } else {
            uart::puts("[SBI-RELOADER] No valid fallback SBI embedded; waiting for 'R'...\r\n");
        }
    };

    flush_dcache_range(TARGET_BASE, boot_len);
    uart::flush_tx(TIMEBASE_HZ / 20);
    GO_TARGET.store(1, Ordering::Release);
}

#[panic_handler]
fn panic(info: &PanicInfo) -> ! {
    uart::puts("\r\n[SBI-RELOADER PANIC] ");
    if let Some(loc) = info.location() {
        uart::puts(loc.file());
        uart::puts(":");
        uart::put_dec(u64::from(loc.line()));
    }
    uart::puts("\r\n");
    loop {
        unsafe {
            asm!("wfi", options(nomem, nostack));
        }
    }
}
