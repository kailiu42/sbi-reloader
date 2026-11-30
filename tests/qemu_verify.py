#!/usr/bin/env python3
"""End-to-end QEMU verification for sbi-reloader."""

import os
import pathlib
import subprocess
import sys
import time

ROOT = pathlib.Path(__file__).resolve().parent.parent
TARGET_DIR = ROOT / "target" / "riscv64gc-unknown-none-elf" / "release"
WORK = ROOT / "target" / "test_artifacts"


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
        "--target", "riscv64gc-unknown-none-elf",
        "-C", "opt-level=s",
        "-C", "code-model=medium",
        "-C", "relocation-model=static",
        "-C", "panic=abort",
        "-C", f"link-arg=-T{ROOT / 'tests' / 'payload.ld'}",
        "--check-cfg", "cfg(test_upload)",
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


def main() -> int:
    WORK.mkdir(parents=True, exist_ok=True)

    fallback_bin = build_test_payload("test_fallback", [])
    upload_bin = build_test_payload("test_upload", ["--cfg", "test_upload"], pad_size=12 * 1024)

    env = os.environ.copy()
    env["FALLBACK_SBI_PATH"] = str(fallback_bin)
    run(["cargo", "build", "--release", "--no-default-features", "--features", "qemu"], env=env)

    reloader_elf = TARGET_DIR / "sbi-reloader"
    reloader_bin = WORK / "sbi-reloader-qemu.bin"
    run(["llvm-objcopy", "-O", "binary", str(reloader_elf), str(reloader_bin)])

    # Verify _start is at byte offset 0 of sbi-reloader-qemu.bin
    nm_out = run(["llvm-nm", "-n", str(reloader_elf)], capture=True).stdout
    first_sym = [l for l in nm_out.splitlines() if " _start" in l or " __image_start" in l]
    print("ELF entry/image symbols:", first_sym)
    assert any("0000000081800000 T _start" in l for l in first_sym), nm_out

    # Test 1: QEMU fallback path (timeout without pressing 'R')
    print("\n=== TEST 1: QEMU Fallback Boot (-smp 4) ===")
    res1 = run(
        [
            "qemu-system-riscv64",
            "-machine", "virt",
            "-smp", "4",
            "-m", "256M",
            "-nographic",
            "-bios", str(reloader_bin),
        ],
        capture=True,
        timeout=20,
    )
    print(res1.stdout)
    assert "arrived=4/4" in res1.stdout, "not all 4 harts arrived at HIGH_BASE"
    assert "Booting fallback SBI" in res1.stdout, "did not enter fallback boot"
    assert "[TEST_FALLBACK_OK] harts=4" in res1.stdout, "fallback payload did not succeed"

    # Test 2: QEMU UART upload + NAK retry on chunk 1
    print("\n=== TEST 2: QEMU UART Upload + NAK Retry (-smp 4) ===")
    sock_path = pathlib.Path("/tmp/sbi_reloader_test.sock")
    if sock_path.exists():
        sock_path.unlink()

    qemu_proc = subprocess.Popen(
        [
            "qemu-system-riscv64",
            "-machine", "virt",
            "-smp", "4",
            "-m", "256M",
            "-nographic",
            "-bios", str(reloader_bin),
            "-serial", f"unix:{sock_path},server",
        ],
        stdout=subprocess.DEVNULL,
        stderr=subprocess.PIPE,
        text=True,
    )
    try:
        up_res = run(
            [
                sys.executable,
                str(ROOT / "scripts" / "upload.py"),
                f"unix://{sock_path}",
                str(upload_bin),
                "--corrupt-chunk", "1",
            ],
            capture=True,
            timeout=30,
        )
        print(up_res.stdout)
        if up_res.stderr:
            print(up_res.stderr, file=sys.stderr)
        rc = qemu_proc.wait(timeout=10)
        assert rc == 0, f"QEMU exited with {rc}: {qemu_proc.stderr.read()}"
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

    print("\nALL QEMU TESTS PASSED!")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
