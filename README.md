# sbi-reloader

Minimal, zero-dependency bare-metal RV64 M-mode in-place SBI reloader over UART, parameterized at compile time via `boards/*.toml` presets (`riscv64imac-unknown-none-elf`).

At boot, one hart atomically elects itself, relocates the image to `reloader_base` (handling overlapping ranges, clearing `.bss`, and optionally flushing D-cache), and waits at a barrier for the remaining harts. The boot hart prints a countdown prompt (`Send 'R' within ...`): if `'R'`/`'r'` arrives over UART before the timeout, it writes an incoming binary to `target_base` with chunked IEEE CRC32 and `ACK`/`NAK` retransmission; otherwise it copies the embedded fallback SBI image to `target_base`. Before jumping to `target_base`, it flushes D-cache and drains UART TX, then releases all harts with their original `a0`, `a1`, and `a2` registers intact.

## Repository Layout

- `boards/`: built-in TOML board configurations (`milkv-pioneer.toml`, `qemu-virt.toml`, `qemu-sifive-u.toml`)
- `src/`: bare-metal SBI reloader (`entry.S`, `main.rs`, `config.rs`, `timer.rs`, `cache.rs`, `uart/`, `protocol.rs`)
- `xtask/`: zero-dependency `cargo xtask` build and verification helper
- `scripts/upload.py`: Python 3 standard-library uploader for `/dev/ttyUSB*` and `unix://` sockets
- `tests/`: bare-metal test payloads (`test_payload.rs`, `payload.ld`) and multi-board QEMU verification script (`qemu_verify.py`)

## Board Configuration

Boards are described by flat `key = value` TOML files parsed at compile time by `build.rs`:

- `target_base`, `reloader_base`, `max_sbi_size`: 8-byte aligned load/relocation addresses and maximum payload size (`stack_size` defaults to `0x10000`)
- `uart_kind`: `"ns16550"` (with `uart_base`, `uart_reg_shift`, `uart_reg_io_width` in `{1, 4}`) or `"sifive"` (with `uart_base`)
- `timer_kind`: `"rdtime"` or `"mtime_mmio"` (with 8-byte aligned `mtime_addr`), plus `timebase_hz`
- `cache_flush`: `"none"`, `"thead"` (guarded by `mvendorid == 0x5b7`), or `"zicbom"` (`cbo.clean`), plus optional `cache_line_size` (power of two, default `64`)
- `expected_harts`, optional `hart_wait_ms` (default `500`), and `countdown_secs`

At compile time, `build.rs` validates required keys, rejects unknown keys, checks alignment and non-overlap between `[target_base, target_base + max_sbi_size)` and `[reloader_base, ...)`, and rejects fallback binaries larger than `max_sbi_size`.

### Built-in Presets

| Field | `milkv-pioneer` | `qemu-virt` | `qemu-sifive-u` |
| --- | --- | --- | --- |
| `target_base` | `0x0000_0000` | `0x8000_0000` | `0x8000_0000` |
| `reloader_base` | `0x0180_0000` | `0x8180_0000` | `0x8180_0000` |
| `max_sbi_size` | `0x0180_0000` | `0x0180_0000` | `0x0180_0000` |
| `uart_kind` | `ns16550` (`shift=2, width=4`) | `ns16550` (`shift=0, width=1`) | `sifive` |
| `uart_base` | `0x70_4000_0000` | `0x1000_0000` | `0x1001_0000` |
| `timer_kind` | `rdtime` | `rdtime` | `mtime_mmio` (`0x0200_bff8`) |
| `timebase_hz` | `50_000_000` | `10_000_000` | `1_000_000` |
| `cache_flush` | `thead` | `none` | `none` |
| `expected_harts` | `64` | `4` | `4` |
| `countdown_secs` | `3` | `2` | `2` |

## Build

Prerequisites: Rust toolchain pinned by `rust-toolchain.toml` (`nightly-2026-05-11` with `riscv64imac-unknown-none-elf`), `llvm-objcopy` (or `rust-objcopy`), and optionally `llvm-nm`.

```bash
# List built-in boards
cargo xtask boards

# Build for Milk-V Pioneer with embedded fallback SBI
cargo xtask build --board milkv-pioneer --fallback /path/to/fw_dynamic.bin

# Build with a custom external board config
cargo xtask build --config /path/to/custom-board.toml --fallback /path/to/fw_dynamic.bin --out /path/to/out.bin

# Run clippy across xtask and all built-in boards
cargo xtask check
```

Direct `cargo build` is also supported by setting `SBI_BOARD=<name>` or `SBI_BOARD_CONFIG=<path>` (plus optional `FALLBACK_SBI_PATH=<path>`):

```bash
SBI_BOARD=milkv-pioneer FALLBACK_SBI_PATH=/path/to/fw_dynamic.bin \
  cargo build --package sbi-reloader --target riscv64imac-unknown-none-elf --release
```

Notes:
- `FALLBACK_SBI_PATH` / `--fallback` embeds a fallback SBI binary into the reloader image. If omitted, the reloader waits for `'R'` instead of booting a fallback.
- On Milk-V Pioneer, back up the original `/boot/tf/riscv64/fw_dynamic.bin` and replace it with `target/sbi-reloader-milkv-pioneer.bin`. Subsequent reboots automatically start the embedded fallback SBI unless `'R'` is sent during the 3-second countdown.

## Upload over UART

`scripts/upload.py` requires only the Python 3 standard library (defaults to `115200` baud, 8N1):

```bash
python3 scripts/upload.py /dev/ttyUSB0 /path/to/rustsbi.bin
```

Common flags:
- `--baud <rate>`: serial baudrate (default `115200`)
- `--wait-timeout <sec>`: seconds to wait for the `Send 'R' within` prompt (default `120.0`)
- `--no-follow`: exit immediately after `CRC_OK` without streaming serial output
- `--follow-until <text>`: after `CRC_OK`, stream output until `<text>` appears or `--follow-timeout` elapses (default `20.0`s)
- `--corrupt-chunk <n>`: flip 1 byte on the first send of chunk `n` to verify `NAK` retry handling

### Wire Protocol

1. Host waits for `Send 'R' within`, transmits `R`, and waits for `UPLOAD_READY`.
2. Host sends a 12-byte little-endian header: magic `0x5342494C` (`"SBIL"`), `total_len` (`u32`), and full-image IEEE CRC32 (`u32`). Target replies `HDR_OK` or `HDR_ERR`.
3. Host transfers 4 KiB chunks (`u16 seq`, `u16 len`, payload bytes, `u32 chunk_crc`). Target replies `A` (`ACK`) or `N` (`NAK`) with up to 8 retries per chunk.
4. Target verifies the IEEE CRC32 over physical memory at `target_base` and replies `CRC_OK` or `CRC_ERR`. On failure, the prompt repeats without jumping to a partial image.

## Verification

Prerequisites: `qemu-system-riscv64`, `llvm-objcopy`, `llvm-nm`, `llvm-objdump`, and Python 3.

```bash
python3 tests/qemu_verify.py
```

The script verifies `qemu-virt` (4-hart fallback and UART upload with `NAK` retry), `qemu-virt` with `cache_flush = "zicbom"` under `-cpu rv64,zicbom=true,cbom_blocksize=64`, `qemu-sifive-u` (SiFive UART + `mtime_mmio` + `rv64imac` hart 0, fallback and upload), `milkv-pioneer` (`_start` at `0x01800000` and T-Head cache instructions), and missing-config build failure.
