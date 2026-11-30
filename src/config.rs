#[cfg(all(feature = "sg2042", feature = "qemu"))]
compile_error!("features `sg2042` and `qemu` are mutually exclusive");

#[cfg(not(any(feature = "sg2042", feature = "qemu")))]
compile_error!("either `sg2042` or `qemu` feature must be enabled");

#[cfg(feature = "sg2042")]
mod plat {
    pub const TARGET_BASE: usize = 0x0000_0000;
    pub const HIGH_BASE: usize = 0x0180_0000;
    pub const MAX_SBI_SIZE: usize = HIGH_BASE - TARGET_BASE;
    pub const UART_BASE: usize = 0x70_4000_0000;
    pub const UART_REG_WIDTH_32: bool = true;
    pub const TIMEBASE_HZ: u64 = 50_000_000;
    pub const EXPECTED_HARTS: u32 = 64;
    pub const COUNTDOWN_SECS: u64 = 3;
}

#[cfg(feature = "qemu")]
mod plat {
    pub const TARGET_BASE: usize = 0x8000_0000;
    pub const HIGH_BASE: usize = 0x8180_0000;
    pub const MAX_SBI_SIZE: usize = HIGH_BASE - TARGET_BASE;
    pub const UART_BASE: usize = 0x1000_0000;
    pub const UART_REG_WIDTH_32: bool = false;
    pub const TIMEBASE_HZ: u64 = 10_000_000;
    pub const EXPECTED_HARTS: u32 = 4;
    pub const COUNTDOWN_SECS: u64 = 2;
}

pub use plat::*;
