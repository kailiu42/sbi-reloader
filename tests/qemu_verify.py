#!/usr/bin/env python3
"""Multi-board QEMU and disassembly verification for sbi-reloader."""

import json
import os
import pathlib
import select
import subprocess
import sys
import tempfile
import time

ROOT = pathlib.Path(__file__).resolve().parent.parent
TARGET = "riscv64imac-unknown-none-elf"


def resolve_target_dir(env: dict[str, str] | None = None) -> pathlib.Path:
    cmd = ["cargo", "metadata", "--no-deps", "--format-version", "1"]
    res = subprocess.run(
        cmd,
        cwd=ROOT,
        env=env,
        check=True,
        text=True,
        capture_output=True,
    )
    return pathlib.Path(json.loads(res.stdout)["target_directory"])


BASE_TARGET_DIR = resolve_target_dir()
TARGET_DIR = BASE_TARGET_DIR / TARGET / "release"
WORK = BASE_TARGET_DIR / "test_artifacts"


def run(cmd, env=None, check=True, capture=False, timeout=None):
    print(f"+ {' '.join(str(c) for c in cmd)}")
    return subprocess.run(
        [str(c) for c in cmd],
        cwd=ROOT,
        env=env,
        check=check,
        text=True,
        capture_output=capture,
        timeout=timeout,
    )


def build_test_payload(name: str, extra_cfgs: list[str], pad_size: int = 0) -> pathlib.Path:
    elf = WORK / f"{name}.elf"
    bin_path = WORK / f"{name}.bin"
    cmd = [
        "rustc",
        "--edition", "2024",
        "--target", TARGET,
        "-C", "opt-level=s",
        "-C", "code-model=medium",
        "-C", "relocation-model=static",
        "-C", "panic=abort",
        "-C", f"link-arg=-T{ROOT / 'tests' / 'payload.ld'}",
        "--check-cfg", "cfg(test_upload)",
        "--check-cfg", "cfg(sifive_u)",
        *extra_cfgs,
        str(ROOT / "tests" / "test_payload.rs"),
        "-o", str(elf),
    ]
    run(cmd)
    run(["llvm-objcopy", "-O", "binary", str(elf), str(bin_path)])
    if pad_size > 0:
        data = bin_path.read_bytes()
        if len(data) < pad_size:
            bin_path.write_bytes(data + b"\xA5" * (pad_size - len(data)))
    return bin_path


def build_reloader(
    board: str | None = None,
    config: pathlib.Path | None = None,
    fallback: pathlib.Path | None = None,
    out: pathlib.Path | None = None,
    env: dict[str, str] | None = None,
) -> pathlib.Path:
    cmd = ["cargo", "xtask", "build"]
    if board is not None:
        cmd.extend(["--board", board])
    if config is not None:
        cmd.extend(["--config", str(config)])
    if fallback is not None:
        cmd.extend(["--fallback", str(fallback)])
    if out is not None:
        cmd.extend(["--out", str(out)])
    run(cmd, env=env)
    if out is None:
        label = board or (config.stem if config is not None and config.stem else "custom")
        out = resolve_target_dir(env=env) / f"sbi-reloader-{label}.bin"
    assert out.is_file(), f"missing built binary {out}"
    return out


def run_qemu_until_marker(cmd: list[str], marker: str, timeout: float = 20.0) -> str:
    print(f"+ {' '.join(cmd)}")
    proc = subprocess.Popen(
        cmd,
        cwd=ROOT,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
    )
    buf = bytearray()
    needle = marker.encode("utf-8")
    deadline = time.monotonic() + timeout
    try:
        assert proc.stdout is not None
        fd = proc.stdout.fileno()
        os.set_blocking(fd, False)
        while time.monotonic() < deadline:
            rem = deadline - time.monotonic()
            r, _, _ = select.select([fd], [], [], min(0.2, max(0.01, rem)))
            if r:
                chunk = os.read(fd, 4096)
                if not chunk:
                    break
                buf.extend(chunk)
                if needle in buf:
                    return buf.decode("utf-8", errors="replace")
            elif proc.poll() is not None:
                break
        text = buf.decode("utf-8", errors="replace")
        err = proc.stderr.read().decode("utf-8", errors="replace") if proc.stderr else ""
        raise AssertionError(
            f"timed out or exited early waiting for {marker!r}; stdout={text!r}; stderr={err!r}"
        )
    finally:
        if proc.poll() is None:
            proc.terminate()
            try:
                proc.wait(timeout=5)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait()


def verify_upload_on_qemu(
    qemu_cmd: list[str],
    sock_path: pathlib.Path,
    upload_bin: pathlib.Path,
    follow_until: str | None = None,
) -> None:
    if sock_path.exists():
        sock_path.unlink()

    qemu_proc = subprocess.Popen(
        qemu_cmd,
        cwd=ROOT,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.PIPE,
        text=True,
    )
    try:
        up_cmd = [
            sys.executable,
            str(ROOT / "scripts" / "upload.py"),
            f"unix://{sock_path}",
            str(upload_bin),
            "--corrupt-chunk", "1",
        ]
        if follow_until is not None:
            up_cmd.extend(["--follow-until", follow_until, "--follow-timeout", "20"])

        up_res = run(up_cmd, capture=True, timeout=30)
        print(up_res.stdout)
        if up_res.stderr:
            print(up_res.stderr, file=sys.stderr)

        if follow_until is None:
            rc = qemu_proc.wait(timeout=10)
            assert rc == 0, f"QEMU exited with {rc}: {qemu_proc.stderr.read()}"
        else:
            qemu_proc.terminate()
            qemu_proc.wait(timeout=5)

        assert "UPLOAD_READY" in up_res.stdout
        assert "HDR_OK" in up_res.stdout
        assert "retransmitting" in up_res.stderr, "NAK retry was not exercised"
        assert "CRC_OK" in up_res.stdout
        assert "Booting uploaded image (12288 bytes)" in up_res.stdout
        assert "[TEST_UPLOAD_OK] harts=4" in up_res.stdout
    finally:
        if qemu_proc.poll() is None:
            qemu_proc.kill()
            qemu_proc.wait()
        if sock_path.exists():
            sock_path.unlink()


def main() -> int:
    WORK.mkdir(parents=True, exist_ok=True)

    virt_fallback = build_test_payload("virt_fallback", [])
    virt_upload = build_test_payload("virt_upload", ["--cfg", "test_upload"], pad_size=12 * 1024)
    sifive_fallback = build_test_payload("sifive_fallback", ["--cfg", "sifive_u"])
    sifive_upload = build_test_payload(
        "sifive_upload", ["--cfg", "sifive_u", "--cfg", "test_upload"], pad_size=12 * 1024
    )

    # Path 1: qemu-virt (ns16550 + rdtime + cache_flush=none)
    print("\n=== PATH 1: qemu-virt Fallback & UART Upload (-smp 4) ===")
    virt_bin = build_reloader(
        board="qemu-virt",
        fallback=virt_fallback,
        out=WORK / "sbi-reloader-virt.bin",
    )
    res_virt = run(
        [
            "qemu-system-riscv64",
            "-machine", "virt",
            "-smp", "4",
            "-m", "256M",
            "-nographic",
            "-bios", str(virt_bin),
        ],
        capture=True,
        timeout=20,
    )
    print(res_virt.stdout)
    assert "board=qemu-virt" in res_virt.stdout
    assert "arrived=4/4" in res_virt.stdout
    assert "Booting fallback SBI" in res_virt.stdout
    assert "[TEST_FALLBACK_OK] harts=4" in res_virt.stdout

    sock_path = pathlib.Path("/tmp/sbi_reloader_test.sock")
    verify_upload_on_qemu(
        [
            "qemu-system-riscv64",
            "-machine", "virt",
            "-smp", "4",
            "-m", "256M",
            "-nographic",
            "-bios", str(virt_bin),
            "-serial", f"unix:{sock_path},server",
        ],
        sock_path,
        virt_upload,
    )

    # Path 2: qemu-virt + zicbom (custom board config override)
    print("\n=== PATH 2: qemu-virt + zicbom (-cpu rv64,zicbom=true) ===")
    zicbom_toml = WORK / "qemu-virt-zicbom.toml"
    base_virt_toml = (ROOT / "boards" / "qemu-virt.toml").read_text(encoding="utf-8")
    assert 'cache_flush = "none"' in base_virt_toml
    zicbom_toml.write_text(
        base_virt_toml.replace('cache_flush = "none"', 'cache_flush = "zicbom"'),
        encoding="utf-8",
    )
    zicbom_bin = build_reloader(
        config=zicbom_toml,
        fallback=virt_fallback,
        out=WORK / "sbi-reloader-virt-zicbom.bin",
    )
    res_zicbom = run(
        [
            "qemu-system-riscv64",
            "-machine", "virt",
            "-cpu", "rv64,zicbom=true,cbom_blocksize=64",
            "-smp", "4",
            "-m", "256M",
            "-nographic",
            "-bios", str(zicbom_bin),
        ],
        capture=True,
        timeout=20,
    )
    print(res_zicbom.stdout)
    assert "board=qemu-virt-zicbom" in res_zicbom.stdout
    assert "arrived=4/4" in res_zicbom.stdout
    assert "[TEST_FALLBACK_OK] harts=4" in res_zicbom.stdout

    # Path 3: qemu-sifive-u (sifive UART + mtime_mmio + rv64imac E51 hart 0)
    print("\n=== PATH 3: qemu-sifive-u Fallback & UART Upload (-smp 4) ===")
    sifive_bin = build_reloader(
        board="qemu-sifive-u",
        fallback=sifive_fallback,
        out=WORK / "sbi-reloader-sifive-u.bin",
    )
    sifive_out = run_qemu_until_marker(
        [
            "qemu-system-riscv64",
            "-machine", "sifive_u",
            "-smp", "4",
            "-m", "256M",
            "-nographic",
            "-bios", str(sifive_bin),
        ],
        "[TEST_FALLBACK_OK] harts=4",
    )
    print(sifive_out)
    assert "board=qemu-sifive-u" in sifive_out
    assert "arrived=4/4" in sifive_out
    assert "Booting fallback SBI" in sifive_out
    assert "[TEST_FALLBACK_OK] harts=4" in sifive_out

    verify_upload_on_qemu(
        [
            "qemu-system-riscv64",
            "-machine", "sifive_u",
            "-smp", "4",
            "-m", "256M",
            "-nographic",
            "-bios", str(sifive_bin),
            "-serial", f"unix:{sock_path},server",
        ],
        sock_path,
        sifive_upload,
        follow_until="[TEST_UPLOAD_OK] harts=4",
    )

    # Path 4: milkv-pioneer (entry address 0x01800000 and T-Head cache ops)
    print("\n=== PATH 4: milkv-pioneer ELF & Disassembly Verification ===")
    build_reloader(
        board="milkv-pioneer",
        out=WORK / "sbi-reloader-milkv-pioneer-check.bin",
    )
    pioneer_elf = TARGET_DIR / "sbi-reloader"
    nm_out = run(["llvm-nm", "-n", str(pioneer_elf)], capture=True).stdout
    assert "0000000001800000 " in nm_out and " _start" in nm_out, nm_out
    assert any("0000000001800000 " in l and l.endswith(" _start") for l in nm_out.splitlines()), nm_out
    assert any("0000000001800000 " in l and l.endswith(" __image_start") for l in nm_out.splitlines()), nm_out

    objdump_out = run(["llvm-objdump", "-d", str(pioneer_elf)], capture=True).stdout
    assert "0275000b" in objdump_out or "th.dcache.civa" in objdump_out, "missing th.dcache.civa"
    assert "01b0000b" in objdump_out or "th.sync.is" in objdump_out, "missing th.sync.is"
    print("milkv-pioneer _start=0x01800000 and T-Head cache instructions verified.")

    # Path 5: CARGO_TARGET_DIR override must not read stale ELF from default target/
    print("\n=== PATH 5: CARGO_TARGET_DIR Override Verification ===")
    base_default_bin = BASE_TARGET_DIR / "sbi-reloader-milkv-pioneer.bin"
    had_base_default = base_default_bin.exists()
    with tempfile.TemporaryDirectory(prefix="sbi_reloader_target_") as tmp:
        tmp_dir = pathlib.Path(tmp)
        custom_target = tmp_dir / "custom_target"
        fb_file = tmp_dir / "fallback.bin"
        fb_bytes = b"CARGO_TARGET_DIR_REGRESSION_MARKER".ljust(16 * 1024, b"\x5A")
        fb_file.write_bytes(fb_bytes)

        abs_env = os.environ.copy()
        abs_env.pop("CARGO_BUILD_TARGET_DIR", None)
        abs_env["CARGO_TARGET_DIR"] = str(custom_target)

        custom_out = tmp_dir / "custom_out.bin"
        build_reloader(
            board="milkv-pioneer",
            fallback=fb_file,
            out=custom_out,
            env=abs_env,
        )
        custom_bytes = custom_out.read_bytes()
        assert len(custom_bytes) >= len(fb_bytes), (
            f"expected fallback image >= {len(fb_bytes)} bytes, got {len(custom_bytes)}"
        )
        assert fb_bytes in custom_bytes, "custom_out does not contain fallback payload from CARGO_TARGET_DIR"

        custom_elf = custom_target / TARGET / "release" / "sbi-reloader"
        assert custom_elf.is_file(), f"missing custom ELF at {custom_elf}"
        custom_nm = run(["llvm-nm", "-n", str(custom_elf)], capture=True).stdout
        assert any("0000000001800000 " in l and l.endswith(" _start") for l in custom_nm.splitlines()), custom_nm
        assert any("0000000001800000 " in l and l.endswith(" __image_start") for l in custom_nm.splitlines()), custom_nm

        default_bin = build_reloader(
            board="milkv-pioneer",
            fallback=fb_file,
            out=None,
            env=abs_env,
        )
        assert default_bin == custom_target / "sbi-reloader-milkv-pioneer.bin", default_bin
        assert default_bin.read_bytes() == custom_bytes
        if not had_base_default:
            assert not base_default_bin.exists(), f"unexpectedly wrote default bin into {base_default_bin}"

        rel_env = os.environ.copy()
        rel_env.pop("CARGO_BUILD_TARGET_DIR", None)
        rel_env["CARGO_TARGET_DIR"] = os.path.relpath(custom_target, ROOT)
        rel_out = tmp_dir / "rel_out.bin"
        rel_bin = build_reloader(
            board="milkv-pioneer",
            fallback=fb_file,
            out=rel_out,
            env=rel_env,
        )
        assert rel_bin.read_bytes() == custom_bytes

    print("CARGO_TARGET_DIR override (absolute, default --out, relative) verified.")

    # Negative check: building sbi-reloader without SBI_BOARD or SBI_BOARD_CONFIG must fail
    print("\n=== NEGATIVE CHECK: Missing Board Config Fails ===")
    clean_env = os.environ.copy()
    for var in ("SBI_BOARD", "SBI_BOARD_CONFIG", "FALLBACK_SBI_PATH"):
        clean_env.pop(var, None)
    neg = run(
        ["cargo", "build", "--package", "sbi-reloader", "--target", TARGET],
        env=clean_env,
        check=False,
        capture=True,
    )
    assert neg.returncode != 0, "expected build without board config to fail"
    assert "board configuration is required" in neg.stderr, neg.stderr
    print("Negative check passed.")

    print("\nALL QEMU TESTS PASSED!")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
