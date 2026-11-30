# sbi-reloader

Minimal, zero-dependency bare-metal RV64 M-mode in-place SBI reloader over UART, with built-in presets for Milk-V Pioneer (SG2042) and QEMU `virt`.

At boot, one hart atomically elects itself, relocates the image to `HIGH_BASE` (clearing `.bss`, and flushing T-Head D-cache via `th.dcache.civa` and `th.sync.is` when `mvendorid == 0x5b7`), and waits at a barrier for the remaining harts. The boot hart prints a countdown prompt (`Send 'R' within ...`): if `'R'`/`'r'` arrives over UART before the timeout, it writes an incoming binary to `TARGET_BASE` with chunked IEEE CRC32 and `ACK`/`NAK` retransmission; otherwise it copies the embedded fallback SBI image to `TARGET_BASE`. Before jumping to `TARGET_BASE`, it flushes D-cache and drains UART TX, then releases all harts with their original `a0`, `a1`, and `a2` registers intact.

## Repository Layout

- `src/`: bare-metal SBI reloader (`entry.S`, `main.rs`, `config.rs`, `uart.rs`, `protocol.rs`)
- `build.rs`: generates the linker script for `HIGH_BASE` and embeds `FALLBACK_SBI_PATH`
- `scripts/upload.py`: Python 3 standard-library uploader for `/dev/ttyUSB*` and `unix://` sockets
- `tests/`: bare-metal test payloads (`test_payload.rs`, `payload.ld`) and QEMU `virt` verification script (`qemu_verify.py`)

## Platform Presets

`sg2042` and `qemu` are mutually exclusive Cargo features (`sg2042` is enabled by default):

| Constant | `sg2042` (default) | `qemu` (`--no-default-features --features qemu`) |
| --- | --- | --- |
| `TARGET_BASE` | `0x0000_0000` | `0x8000_0000` |
| `HIGH_BASE` | `0x0180_0000` | `0x8180_0000` |
| `MAX_SBI_SIZE` | `0x0180_0000` (24 MiB) | `0x0180_0000` (24 MiB) |
| `UART_BASE` | `0x70_4000_0000` | `0x1000_0000` |
| `UART_REG_WIDTH_32` | `true` | `false` |
| `TIMEBASE_HZ` | `50_000_000` | `10_000_000` |
| `EXPECTED_HARTS` | `64` | `4` |
| `COUNTDOWN_SECS` | `3` | `2` |

## Build for Milk-V Pioneer (SG2042)

Prerequisites: Rust toolchain pinned by `rust-toolchain.toml` (`nightly-2026-05-11` with `riscv64gc-unknown-none-elf`) and `llvm-objcopy`.

```bash
FALLBACK_SBI_PATH=/path/to/fw_dynamic.bin cargo build --release
llvm-objcopy -O binary \
  target/riscv64gc-unknown-none-elf/release/sbi-reloader \
  target/sbi-reloader-sg2042.bin
```

Notes:
- `FALLBACK_SBI_PATH` embeds a fallback SBI binary into the reloader image. If unset or empty, the reloader waits for `'R'` instead of booting a fallback.
- On Milk-V Pioneer, back up the original `/boot/tf/riscv64/fw_dynamic.bin` and replace it with `target/sbi-reloader-sg2042.bin`. Subsequent reboots automatically start the embedded fallback SBI unless `'R'` is sent during the 3-second countdown.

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
4. Target verifies the IEEE CRC32 over physical memory at `TARGET_BASE` and replies `CRC_OK` or `CRC_ERR`. On failure, the prompt repeats without jumping to a partial image.

## QEMU Verification

Prerequisites: `qemu-system-riscv64`, `llvm-objcopy`, `llvm-nm`, and Python 3.

```bash
python3 tests/qemu_verify.py
```

The script builds two bare-metal 4-hart test payloads (`tests/test_payload.rs`), builds the `qemu` feature binary, checks that `_start` is linked at `0x81800000`, and runs both timeout fallback boot and chunked UART upload with an injected corruption retry on `qemu-system-riscv64 -machine virt -smp 4`.
