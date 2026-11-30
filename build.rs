use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::{env, fs};

#[derive(Clone, Debug)]
enum TomlVal {
    Int(u64),
    Str(String),
}

struct Entry {
    line: usize,
    val: TomlVal,
}

fn available_boards(manifest_dir: &Path) -> Vec<String> {
    let boards_dir = manifest_dir.join("boards");
    let Ok(entries) = fs::read_dir(&boards_dir) else {
        return Vec::new();
    };
    let mut names = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|s| s.to_str()) == Some("toml")
            && let Some(stem) = path.file_stem().and_then(|s| s.to_str())
        {
            names.push(stem.to_string());
        }
    }
    names.sort();
    names
}

fn resolve_board_path(manifest_dir: &Path) -> (String, PathBuf) {
    let boards = available_boards(manifest_dir);
    let board_list = if boards.is_empty() {
        "<none>".to_string()
    } else {
        boards.join(", ")
    };

    if let Some(cfg) = env::var_os("SBI_BOARD_CONFIG")
        && !cfg.is_empty()
    {
        let path = PathBuf::from(&cfg);
        assert!(
            path.is_file(),
            "SBI_BOARD_CONFIG '{}' does not exist or is not a file",
            path.display()
        );
        let name = path
            .file_stem()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("custom")
            .to_string();
        return (name, path);
    }

    if let Some(board_os) = env::var_os("SBI_BOARD")
        && !board_os.is_empty()
    {
        let board = board_os.to_str().expect("SBI_BOARD must be valid UTF-8");
        assert!(
            !board.contains('/') && !board.contains('\\') && !board.contains(".."),
            "invalid SBI_BOARD '{board}': must be a board name without path separators"
        );
        let path = manifest_dir.join("boards").join(format!("{board}.toml"));
        assert!(
            path.is_file(),
            "unknown SBI_BOARD '{board}' (expected '{}'); available boards: {board_list}",
            path.display()
        );
        return (board.to_string(), path);
    }

    panic!(
        "board configuration is required: set SBI_BOARD=<name> or SBI_BOARD_CONFIG=<path> \
         (or run `cargo xtask build --board <name>`).\nAvailable built-in boards: {board_list}"
    );
}

fn strip_comment(line: &str) -> &str {
    let mut in_quotes = false;
    let mut escaped = false;
    for (idx, ch) in line.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if in_quotes && ch == '\\' {
            escaped = true;
            continue;
        }
        if ch == '"' {
            in_quotes = !in_quotes;
            continue;
        }
        if ch == '#' && !in_quotes {
            return &line[..idx];
        }
    }
    line
}

fn parse_uint(raw: &str, path: &Path, line_no: usize, key: &str) -> u64 {
    let (radix, body) =
        if let Some(rest) = raw.strip_prefix("0x").or_else(|| raw.strip_prefix("0X")) {
            (16, rest)
        } else {
            (10, raw)
        };
    assert!(
        !body.is_empty() && !body.starts_with('_') && !body.ends_with('_') && !body.contains("__"),
        "{}:{line_no}: invalid integer '{raw}' for '{key}'",
        path.display()
    );
    let clean: String = body.chars().filter(|&c| c != '_').collect();
    assert!(
        !clean.is_empty(),
        "{}:{line_no}: invalid integer '{raw}' for '{key}'",
        path.display()
    );
    u64::from_str_radix(&clean, radix).unwrap_or_else(|err| {
        panic!(
            "{}:{line_no}: failed to parse integer '{raw}' for '{key}': {err}",
            path.display()
        )
    })
}

fn parse_toml_value(raw: &str, path: &Path, line_no: usize, key: &str) -> TomlVal {
    if let Some(rest) = raw.strip_prefix('"') {
        let Some(inner) = rest.strip_suffix('"') else {
            panic!(
                "{}:{line_no}: unterminated string for '{key}'",
                path.display()
            );
        };
        assert!(
            !inner.contains('"') && !inner.contains('\\'),
            "{}:{line_no}: unsupported escape or quote inside string for '{key}'",
            path.display()
        );
        TomlVal::Str(inner.to_string())
    } else {
        TomlVal::Int(parse_uint(raw, path, line_no, key))
    }
}

fn parse_flat_toml(path: &Path) -> BTreeMap<String, Entry> {
    const KNOWN_KEYS: &[&str] = &[
        "target_base",
        "reloader_base",
        "max_sbi_size",
        "stack_size",
        "uart_kind",
        "uart_base",
        "uart_reg_shift",
        "uart_reg_io_width",
        "timer_kind",
        "mtime_addr",
        "timebase_hz",
        "cache_flush",
        "cache_line_size",
        "expected_harts",
        "hart_wait_ms",
        "countdown_secs",
    ];

    let text = fs::read_to_string(path)
        .unwrap_or_else(|err| panic!("failed to read '{}': {err}", path.display()));
    let mut map = BTreeMap::new();

    for (idx, raw_line) in text.lines().enumerate() {
        let line_no = idx + 1;
        let line = strip_comment(raw_line).trim();
        if line.is_empty() {
            continue;
        }
        assert!(
            !line.starts_with('['),
            "{}:{line_no}: nested TOML tables are not supported: {line}",
            path.display()
        );
        let Some((k, v)) = line.split_once('=') else {
            panic!(
                "{}:{line_no}: expected 'key = value', got: {line}",
                path.display()
            );
        };
        let key = k.trim();
        let val_str = v.trim();
        assert!(
            !key.is_empty() && !val_str.is_empty(),
            "{}:{line_no}: empty key or value in '{line}'",
            path.display()
        );
        assert!(
            KNOWN_KEYS.contains(&key),
            "{}:{line_no}: unknown configuration key '{key}'",
            path.display()
        );
        assert!(
            !map.contains_key(key),
            "{}:{line_no}: duplicate key '{key}'",
            path.display()
        );
        let val = parse_toml_value(val_str, path, line_no, key);
        map.insert(key.to_string(), Entry { line: line_no, val });
    }

    map
}

fn req_u64(map: &BTreeMap<String, Entry>, path: &Path, key: &str) -> u64 {
    let entry = map
        .get(key)
        .unwrap_or_else(|| panic!("{}: missing required key '{key}'", path.display()));
    match &entry.val {
        TomlVal::Int(n) => *n,
        TomlVal::Str(s) => panic!(
            "{}:{}: expected integer for '{key}', got string \"{s}\"",
            path.display(),
            entry.line
        ),
    }
}

fn opt_u64(map: &BTreeMap<String, Entry>, path: &Path, key: &str) -> Option<u64> {
    let entry = map.get(key)?;
    match &entry.val {
        TomlVal::Int(n) => Some(*n),
        TomlVal::Str(s) => panic!(
            "{}:{}: expected integer for '{key}', got string \"{s}\"",
            path.display(),
            entry.line
        ),
    }
}

fn req_str<'a>(map: &'a BTreeMap<String, Entry>, path: &Path, key: &str) -> &'a str {
    let entry = map
        .get(key)
        .unwrap_or_else(|| panic!("{}: missing required key '{key}'", path.display()));
    match &entry.val {
        TomlVal::Str(s) => s.as_str(),
        TomlVal::Int(n) => panic!(
            "{}:{}: expected string for '{key}', got integer {n}",
            path.display(),
            entry.line
        ),
    }
}

fn main() {
    println!("cargo:rerun-if-env-changed=SBI_BOARD");
    println!("cargo:rerun-if-env-changed=SBI_BOARD_CONFIG");
    println!("cargo:rerun-if-env-changed=FALLBACK_SBI_PATH");

    let manifest_dir =
        PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR not set"));
    let out_dir = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR not set"));

    let (board_name, board_path) = resolve_board_path(&manifest_dir);
    println!("cargo:rerun-if-changed={}", board_path.display());

    let cfg = parse_flat_toml(&board_path);

    let target_base = req_u64(&cfg, &board_path, "target_base");
    let reloader_base = req_u64(&cfg, &board_path, "reloader_base");
    let max_sbi_size = req_u64(&cfg, &board_path, "max_sbi_size");
    let stack_size = opt_u64(&cfg, &board_path, "stack_size").unwrap_or(0x10000);

    assert!(
        target_base.is_multiple_of(8),
        "{}: target_base (0x{target_base:x}) must be 8-byte aligned",
        board_path.display()
    );
    assert!(
        reloader_base.is_multiple_of(8),
        "{}: reloader_base (0x{reloader_base:x}) must be 8-byte aligned",
        board_path.display()
    );
    assert!(
        max_sbi_size > 0,
        "{}: max_sbi_size must be > 0",
        board_path.display()
    );
    assert!(
        stack_size >= 0x1000 && stack_size.is_multiple_of(16),
        "{}: stack_size (0x{stack_size:x}) must be >= 0x1000 and 16-byte aligned",
        board_path.display()
    );

    let uart_kind_str = req_str(&cfg, &board_path, "uart_kind");
    let uart_base = req_u64(&cfg, &board_path, "uart_base");
    let (uart_kind_rust, uart_reg_shift, uart_reg_io_width) = match uart_kind_str {
        "ns16550" => {
            let shift = req_u64(&cfg, &board_path, "uart_reg_shift");
            let width = req_u64(&cfg, &board_path, "uart_reg_io_width");
            assert!(
                shift <= 4,
                "{}: uart_reg_shift ({shift}) must be <= 4",
                board_path.display()
            );
            assert!(
                width == 1 || width == 4,
                "{}: uart_reg_io_width ({width}) must be 1 or 4",
                board_path.display()
            );
            ("UartKind::Ns16550", shift, width)
        }
        "sifive" => {
            let shift = opt_u64(&cfg, &board_path, "uart_reg_shift").unwrap_or(0);
            let width = opt_u64(&cfg, &board_path, "uart_reg_io_width").unwrap_or(4);
            assert!(
                shift == 0 && width == 4,
                "{}: sifive UART requires uart_reg_shift = 0 and uart_reg_io_width = 4 when specified",
                board_path.display()
            );
            ("UartKind::SiFive", 0, 4)
        }
        other => panic!(
            "{}: unsupported uart_kind '{other}' (expected \"ns16550\" or \"sifive\")",
            board_path.display()
        ),
    };

    let timer_kind_str = req_str(&cfg, &board_path, "timer_kind");
    let (timer_kind_rust, mtime_addr) = match timer_kind_str {
        "rdtime" => {
            assert!(
                !cfg.contains_key("mtime_addr"),
                "{}: mtime_addr is only allowed when timer_kind = \"mtime_mmio\"",
                board_path.display()
            );
            ("TimerKind::Rdtime", 0)
        }
        "mtime_mmio" => {
            let addr = req_u64(&cfg, &board_path, "mtime_addr");
            assert!(
                addr != 0 && addr.is_multiple_of(8),
                "{}: mtime_addr (0x{addr:x}) must be non-zero and 8-byte aligned",
                board_path.display()
            );
            ("TimerKind::MtimeMmio", addr)
        }
        other => panic!(
            "{}: unsupported timer_kind '{other}' (expected \"rdtime\" or \"mtime_mmio\")",
            board_path.display()
        ),
    };
    let timebase_hz = req_u64(&cfg, &board_path, "timebase_hz");
    assert!(
        timebase_hz > 0,
        "{}: timebase_hz must be > 0",
        board_path.display()
    );

    let cache_flush_str = req_str(&cfg, &board_path, "cache_flush");
    let (cache_flush_rust, cache_flush_asm) = match cache_flush_str {
        "none" => ("CacheFlush::None", 0u64),
        "thead" => ("CacheFlush::THead", 1u64),
        "zicbom" => ("CacheFlush::Zicbom", 2u64),
        other => panic!(
            "{}: unsupported cache_flush '{other}' (expected \"none\", \"thead\", or \"zicbom\")",
            board_path.display()
        ),
    };
    let cache_line_size = opt_u64(&cfg, &board_path, "cache_line_size").unwrap_or(64);
    assert!(
        cache_line_size >= 16 && cache_line_size.is_power_of_two(),
        "{}: cache_line_size ({cache_line_size}) must be >= 16 and a power of two",
        board_path.display()
    );

    let expected_harts = req_u64(&cfg, &board_path, "expected_harts");
    assert!(
        expected_harts >= 1 && expected_harts <= u64::from(u32::MAX),
        "{}: expected_harts ({expected_harts}) out of range",
        board_path.display()
    );
    let hart_wait_ms = opt_u64(&cfg, &board_path, "hart_wait_ms").unwrap_or(500);
    let countdown_secs = req_u64(&cfg, &board_path, "countdown_secs");

    let fallback_dest = out_dir.join("fallback_sbi.bin");
    match env::var_os("FALLBACK_SBI_PATH") {
        Some(path) if !path.is_empty() => {
            let src = PathBuf::from(&path);
            println!("cargo:rerun-if-changed={}", src.display());
            fs::copy(&src, &fallback_dest).unwrap_or_else(|err| {
                panic!(
                    "failed to copy FALLBACK_SBI_PATH '{}' to '{}': {err}",
                    src.display(),
                    fallback_dest.display()
                )
            });
        }
        _ => {
            fs::write(&fallback_dest, []).expect("failed to write empty fallback_sbi.bin");
        }
    }

    let fallback_len = fs::metadata(&fallback_dest)
        .expect("failed to stat fallback_sbi.bin")
        .len();
    assert!(
        fallback_len <= max_sbi_size,
        "{}: fallback SBI ({fallback_len} bytes) exceeds max_sbi_size ({max_sbi_size} bytes)",
        board_path.display()
    );

    let target_end = target_base
        .checked_add(max_sbi_size)
        .expect("target_base + max_sbi_size overflow");
    let reloader_footprint = fallback_len
        .checked_add(stack_size)
        .and_then(|v| v.checked_add(0x10000))
        .expect("reloader footprint overflow");
    let reloader_end = reloader_base
        .checked_add(reloader_footprint)
        .expect("reloader_base + reloader footprint overflow");
    assert!(
        target_end <= reloader_base || reloader_end <= target_base,
        "{}: target window [0x{target_base:x}, 0x{target_end:x}) overlaps reloader region [0x{reloader_base:x}, 0x{reloader_end:x})",
        board_path.display()
    );

    let linker_script = format!(
        r#"OUTPUT_ARCH(riscv)
ENTRY(_start)

SECTIONS {{
    . = 0x{reloader_base:x};
    __image_start = .;

    .text.entry : {{
        KEEP(*(.text.entry))
    }}

    .text : ALIGN(4) {{
        *(.text .text.*)
    }}

    .rodata : ALIGN(8) {{
        *(.rodata .rodata.* .srodata .srodata.*)
    }}

    .data : ALIGN(8) {{
        *(.data .data.* .sdata .sdata.*)
    }}

    . = ALIGN(8);
    __image_end = .;

    .bss (NOLOAD) : ALIGN(8) {{
        __bss_start = .;
        *(.bss .bss.* .sbss .sbss.*)
        *(COMMON)
        . = ALIGN(16);
        __stack_bottom = .;
        . += 0x{stack_size:x};
        __stack_top = .;
        . = ALIGN(8);
        __bss_end = .;
    }}

    /DISCARD/ : {{
        *(.eh_frame*)
        *(.comment)
    }}
}}
"#
    );

    let ld_path = out_dir.join("linker.ld");
    fs::write(&ld_path, linker_script).expect("failed to write linker.ld");
    println!("cargo:rustc-link-arg=-T{}", ld_path.display());

    let board_rs = format!(
        r#"pub const BOARD_NAME: &str = {board_name:?};
pub const TARGET_BASE: usize = 0x{target_base:x};
pub const RELOADER_BASE: usize = 0x{reloader_base:x};
pub const MAX_SBI_SIZE: usize = 0x{max_sbi_size:x};
pub const UART_KIND: UartKind = {uart_kind_rust};
pub const UART_BASE: usize = 0x{uart_base:x};
#[allow(dead_code)]
pub const UART_REG_SHIFT: usize = {uart_reg_shift};
#[allow(dead_code)]
pub const UART_REG_IO_WIDTH: usize = {uart_reg_io_width};
pub const TIMER_KIND: TimerKind = {timer_kind_rust};
#[allow(dead_code)]
pub const MTIME_ADDR: usize = 0x{mtime_addr:x};
pub const TIMEBASE_HZ: u64 = {timebase_hz};
pub const CACHE_FLUSH: CacheFlush = {cache_flush_rust};
pub const CACHE_FLUSH_ASM: usize = {cache_flush_asm};
pub const CACHE_LINE_SIZE: usize = {cache_line_size};
pub const EXPECTED_HARTS: u32 = {expected_harts};
pub const HART_WAIT_MS: u64 = {hart_wait_ms};
pub const COUNTDOWN_SECS: u64 = {countdown_secs};
"#
    );

    let cfg_rs_path = out_dir.join("board_config.rs");
    fs::write(&cfg_rs_path, board_rs).expect("failed to write board_config.rs");
}
