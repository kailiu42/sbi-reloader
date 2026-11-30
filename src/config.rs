#[allow(dead_code)]
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum UartKind {
    Ns16550,
    SiFive,
}

#[allow(dead_code)]
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum TimerKind {
    Rdtime,
    MtimeMmio,
}

#[allow(dead_code)]
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum CacheFlush {
    None,
    THead,
    Zicbom,
}

include!(concat!(env!("OUT_DIR"), "/board_config.rs"));
