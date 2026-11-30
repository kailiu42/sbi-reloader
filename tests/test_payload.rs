#![no_std]
#![no_main]

use core::arch::{asm, global_asm};
use core::panic::PanicInfo;
use core::ptr::{read_volatile, write_volatile};
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};

#[cfg(not(sifive_u))]
const UART_BASE: usize = 0x1000_0000;
#[cfg(sifive_u)]
const UART_BASE: usize = 0x1001_0000;
#[cfg(not(sifive_u))]
const FINISHER_ADDR: usize = 0x0010_0000;
const EXPECTED_HARTS: u32 = 4;

static ARRIVED: AtomicU32 = AtomicU32::new(0);
static BAD_ARGS: AtomicBool = AtomicBool::new(false);

#[cfg(not(test_upload))]
const TAG: &str = "[TEST_FALLBACK_OK]";
#[cfg(test_upload)]
const TAG: &str = "[TEST_UPLOAD_OK]";

global_asm!(
    r#"
    .option arch, +a
    .section .text.entry, "ax", %progbits
    .globl _start
_start:
    mv      s0, a0
    mv      s1, a1
    mv      s2, a2

    lla     t0, _bss_flag
    li      t1, 1
    amoswap.w.aq t1, t1, 0(t0)
    bnez    t1, 2f

    lla     t0, __bss_start
    lla     t1, __bss_end
1:
    bgeu    t0, t1, 3f
    sd      zero, 0(t0)
    addi    t0, t0, 8
    j       1b
3:
    lla     t0, _bss_done
    li      t1, 1
    amoswap.w.rl zero, t1, 0(t0)
    j       4f

2:
    lla     t0, _bss_done
5:
    lw      t1, 0(t0)
    beqz    t1, 5b
    fence   r, rw

4:
    csrr    t0, mhartid
    slli    t0, t0, 12
    lla     sp, __stack_top
    sub     sp, sp, t0
    mv      a0, s0
    mv      a1, s1
    mv      a2, s2
    call    payload_main
6:
    wfi
    j       6b

    .balign 4
_bss_flag:
    .word 0
_bss_done:
    .word 0
"#
);

#[cfg(not(sifive_u))]
fn putc(b: u8) {
    unsafe {
        while (read_volatile((UART_BASE + 5) as *const u8) & (1 << 5)) == 0 {}
        write_volatile(UART_BASE as *mut u8, b);
    }
}

#[cfg(sifive_u)]
fn putc(b: u8) {
    unsafe {
        while (read_volatile(UART_BASE as *const u32) & (1 << 31)) != 0 {}
        write_volatile(UART_BASE as *mut u32, u32::from(b));
    }
}

fn puts(s: &str) {
    for &b in s.as_bytes() {
        putc(b);
    }
}

fn put_hex(val: usize) {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    puts("0x");
    let mut started = false;
    let mut shift = (usize::BITS as usize) - 4;
    loop {
        let nib = (val >> shift) & 0xf;
        if nib != 0 || started || shift == 0 {
            started = true;
            putc(HEX[nib]);
        }
        if shift == 0 {
            break;
        }
        shift -= 4;
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn payload_main(a0: usize, a1: usize, a2: usize) {
    let mhartid: usize;
    unsafe { asm!("csrr {}, mhartid", out(reg) mhartid) };
    if a0 != mhartid || a1 == 0 {
        BAD_ARGS.store(true, Ordering::Release);
    }
    let idx = ARRIVED.fetch_add(1, Ordering::AcqRel) + 1;
    if idx == EXPECTED_HARTS {
        if BAD_ARGS.load(Ordering::Acquire) {
            puts("[TEST_FAIL] bad boot registers\r\n");
        } else {
            puts(TAG);
            puts(" harts=4 a1=");
            put_hex(a1);
            puts(" a2=");
            put_hex(a2);
            puts("\r\n");
        }
        #[cfg(not(sifive_u))]
        unsafe {
            write_volatile(FINISHER_ADDR as *mut u32, 0x5555);
        }
    }
}

#[panic_handler]
fn panic(_: &PanicInfo) -> ! {
    loop {
        unsafe { asm!("wfi") };
    }
}
