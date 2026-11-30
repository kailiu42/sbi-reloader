#!/usr/bin/env python3
"""Serial / UNIX-socket uploader for sbi-reloader."""

import argparse
import os
import select
import socket
import struct
import sys
import termios
import time
import zlib

MAGIC = 0x5342494C
CHUNK_SIZE = 4096
ACK = b"A"
NAK = b"N"
MAX_CHUNK_RETRIES = 8


class Transport:
    def read(self, n: int, timeout: float) -> bytes:
        raise NotImplementedError

    def write(self, data: bytes) -> None:
        raise NotImplementedError

    def fileno(self) -> int:
        raise NotImplementedError

    def close(self) -> None:
        raise NotImplementedError


class UnixTransport(Transport):
    def __init__(self, path: str) -> None:
        deadline = time.monotonic() + 10.0
        while True:
            sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
            try:
                sock.connect(path)
                self.sock = sock
                return
            except OSError:
                sock.close()
                if time.monotonic() >= deadline:
                    raise
                time.sleep(0.05)

    def read(self, n: int, timeout: float) -> bytes:
        self.sock.settimeout(timeout)
        try:
            return self.sock.recv(n)
        except TimeoutError:
            return b""
        except OSError:
            return b""

    def write(self, data: bytes) -> None:
        self.sock.sendall(data)

    def fileno(self) -> int:
        return self.sock.fileno()

    def close(self) -> None:
        self.sock.close()


class SerialTransport(Transport):
    def __init__(self, dev: str, baud: int = 115200) -> None:
        baud_const = getattr(termios, f"B{baud}")
        self.fd = os.open(dev, os.O_RDWR | os.O_NOCTTY | os.O_NONBLOCK)
        attrs = termios.tcgetattr(self.fd)
        attrs[0] = 0
        attrs[1] = 0
        attrs[2] = termios.CS8 | termios.CREAD | termios.CLOCAL
        attrs[3] = 0
        attrs[4] = baud_const
        attrs[5] = baud_const
        attrs[6][termios.VMIN] = 0
        attrs[6][termios.VTIME] = 0
        termios.tcsetattr(self.fd, termios.TCSANOW, attrs)
        termios.tcflush(self.fd, termios.TCIOFLUSH)

    def read(self, n: int, timeout: float) -> bytes:
        r, _, _ = select.select([self.fd], [], [], timeout)
        if not r:
            return b""
        try:
            return os.read(self.fd, n)
        except BlockingIOError:
            return b""

    def write(self, data: bytes) -> None:
        view = memoryview(data)
        sent = 0
        while sent < len(view):
            _, w, _ = select.select([], [self.fd], [], 5.0)
            if not w:
                raise TimeoutError("serial write timeout")
            written = os.write(self.fd, view[sent:])
            sent += written

    def fileno(self) -> int:
        return self.fd

    def close(self) -> None:
        os.close(self.fd)


def open_transport(target: str, baud: int) -> Transport:
    if target.startswith("unix://"):
        return UnixTransport(target[len("unix://"):])
    return SerialTransport(target, baud=baud)


def read_until(tx: Transport, needles: tuple[bytes, ...], timeout: float) -> bytes:
    buf = bytearray()
    deadline = time.monotonic() + timeout
    while True:
        rem = deadline - time.monotonic()
        if rem <= 0:
            raise TimeoutError(f"timed out waiting for {needles!r}, got tail={bytes(buf[-120:])!r}")
        chunk = tx.read(1024, min(0.2, rem))
        if chunk:
            sys.stdout.buffer.write(chunk)
            sys.stdout.buffer.flush()
            buf.extend(chunk)
            for needle in needles:
                if needle in buf:
                    return needle


def read_ack_or_nak(tx: Transport, timeout: float) -> bytes:
    deadline = time.monotonic() + timeout
    while True:
        rem = deadline - time.monotonic()
        if rem <= 0:
            return b""
        chunk = tx.read(64, min(0.1, rem))
        for b in chunk:
            ch = bytes([b])
            if ch in (ACK, NAK):
                return ch


def main() -> int:
    parser = argparse.ArgumentParser(description="Upload firmware to sbi-reloader")
    parser.add_argument("target", help="/dev/ttyUSB0 or unix:///path/to/socket")
    parser.add_argument("firmware", help="Path to flat binary firmware image")
    parser.add_argument("--baud", type=int, default=115200, help="Serial baudrate (default: 115200)")
    parser.add_argument(
        "--corrupt-chunk",
        type=int,
        default=-1,
        help="Corrupt 1 byte on first send of chunk N to verify NAK retry",
    )
    parser.add_argument(
        "--no-follow",
        action="store_true",
        help="Exit immediately after CRC_OK instead of streaming boot output",
    )
    parser.add_argument(
        "--wait-timeout",
        type=float,
        default=120.0,
        help="Seconds to wait for sbi-reloader prompt (default: 120.0)",
    )
    parser.add_argument(
        "--follow-until",
        type=str,
        default=None,
        help="After CRC_OK, stream output until this text appears or --follow-timeout elapses",
    )
    parser.add_argument(
        "--follow-timeout",
        type=float,
        default=20.0,
        help="Max seconds to stream when --follow-until is set (default: 20.0)",
    )
    args = parser.parse_args()

    with open(args.firmware, "rb") as f:
        data = f.read()
    if not data:
        raise SystemExit("firmware file is empty")

    total_len = len(data)
    full_crc = zlib.crc32(data) & 0xFFFFFFFF

    tx = open_transport(args.target, args.baud)
    try:
        read_until(tx, (b"Send 'R' within",), timeout=args.wait_timeout)
        tx.write(b"R")

        read_until(tx, (b"UPLOAD_READY",), timeout=5.0)
        tx.write(struct.pack("<III", MAGIC, total_len, full_crc))

        hdr_res = read_until(tx, (b"HDR_OK", b"HDR_ERR"), timeout=15.0)
        if hdr_res != b"HDR_OK":
            raise RuntimeError("sbi-reloader rejected header")

        corrupt_pending = args.corrupt_chunk
        offset = 0
        seq = 0
        while offset < total_len:
            payload = bytearray(data[offset : offset + CHUNK_SIZE])
            chunk_crc = zlib.crc32(payload) & 0xFFFFFFFF
            if seq == corrupt_pending:
                payload[0] ^= 0xFF
                corrupt_pending = -1
                sys.stderr.write(f"\n[upload.py] intentionally corrupting chunk {seq}\n")
                sys.stderr.flush()

            frame = struct.pack("<HH", seq, len(payload)) + bytes(payload) + struct.pack("<I", chunk_crc)
            ok = False
            for attempt in range(1, MAX_CHUNK_RETRIES + 1):
                tx.write(frame)
                resp = read_ack_or_nak(tx, timeout=4.0)
                if resp == ACK:
                    ok = True
                    break
                sys.stderr.write(
                    f"[upload.py] chunk {seq} got {resp!r} on attempt {attempt}, retransmitting...\n"
                )
                sys.stderr.flush()
                if attempt == 1 and args.corrupt_chunk == seq:
                    # Restore clean payload on retry
                    payload = data[offset : offset + CHUNK_SIZE]
                    frame = (
                        struct.pack("<HH", seq, len(payload))
                        + payload
                        + struct.pack("<I", chunk_crc)
                    )
            if not ok:
                raise RuntimeError(f"failed to send chunk {seq} after {MAX_CHUNK_RETRIES} retries")

            offset += len(payload)
            seq += 1
            pct = (offset * 100) // total_len
            sys.stderr.write(f"\r[upload.py] {offset}/{total_len} bytes ({pct}%)")
            sys.stderr.flush()

        sys.stderr.write("\n")
        sys.stderr.flush()

        crc_res = read_until(tx, (b"CRC_OK", b"CRC_ERR"), timeout=15.0)
        if crc_res != b"CRC_OK":
            raise RuntimeError("sbi-reloader reported CRC_ERR")

        if args.no_follow:
            return 0

        if args.follow_until is not None:
            needle = args.follow_until.encode("utf-8")
            follow_deadline = time.monotonic() + args.follow_timeout
            tail = bytearray()
            while time.monotonic() < follow_deadline:
                rem = follow_deadline - time.monotonic()
                chunk = tx.read(1024, min(0.25, max(0.01, rem)))
                if chunk:
                    sys.stdout.buffer.write(chunk)
                    sys.stdout.buffer.flush()
                    tail.extend(chunk)
                    if needle in tail:
                        break
                    if len(tail) > 8192:
                        del tail[:-4096]
            return 0

        # Stream console output until EOF (QEMU shutdown) or Ctrl-C.
        while True:
            chunk = tx.read(1024, 0.25)
            if chunk:
                sys.stdout.buffer.write(chunk)
                sys.stdout.buffer.flush()
            elif args.target.startswith("unix://"):
                # Detect peer disconnect on UNIX stream socket.
                r, _, _ = select.select([tx.fileno()], [], [], 0.05)
                if r:
                    probe = tx.read(1, 0.01)
                    if probe == b"":
                        break
                    sys.stdout.buffer.write(probe)
                    sys.stdout.buffer.flush()
    finally:
        tx.close()
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
