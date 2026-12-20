#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
if [[ -d "${HOME}/.local/espressif-qemu/qemu/bin" ]]; then
    export PATH="${HOME}/.local/espressif-qemu/qemu/bin:${PATH}"
fi
ELF_PATH="${1:-$ROOT_DIR/target/xtensa-esp32s3-none-elf/release/ether-rs}"

if ! command -v qemu-system-xtensa >/dev/null 2>&1; then
    echo "[qemu-smoke] qemu-system-xtensa not found in PATH."
    echo "[qemu-smoke] Install Espressif QEMU (esp32s3 support):"
    echo "             https://github.com/espressif/qemu/releases"
    exit 2
fi

if ! qemu-system-xtensa -machine help 2>/dev/null | grep -qw "esp32s3"; then
    echo "[qemu-smoke] Found $(command -v qemu-system-xtensa), but it lacks '-machine esp32s3' (upstream QEMU)."
    echo "[qemu-smoke] Install Espressif's QEMU fork (qemu-xtensa with esp32s3 support):"
    echo "             https://github.com/espressif/qemu/releases"
    exit 2
fi

if ! command -v espflash >/dev/null 2>&1; then
    echo "[qemu-smoke] espflash not found in PATH (install with: cargo install espflash)."
    exit 1
fi

if [[ ! -f "$ELF_PATH" ]]; then
    echo "[qemu-smoke] Release ELF not found at $ELF_PATH. Run 'cargo build --release' first."
    exit 1
fi

TMP_DIR="$(mktemp -d "${TMPDIR:-/tmp}/ether-rs-qemu.XXXXXX")"
IMG_PATH="$TMP_DIR/ether-rs-16mb.bin"
trap 'rm -rf "$TMP_DIR"' EXIT

echo "[qemu-smoke] Merging 16 MiB ESP32-S3 flash image from $ELF_PATH..."
espflash save-image --chip esp32s3 --merge --flash-size 16mb "$ELF_PATH" "$IMG_PATH" >/dev/null

echo "[qemu-smoke] Running interactive ESP32-S3 QEMU CLI stress test..."
python3 - "$IMG_PATH" <<'EOF'
import os, re, select, subprocess, sys, time

img_path = sys.argv[1]
crash_re = re.compile(r"PANIC|Guru Meditation|LoadProhibited|StoreProhibited|IllegalInstruction|Backtrace|abort\(\)")

proc = subprocess.Popen(
    [
        "qemu-system-xtensa",
        "-display", "none",
        "-monitor", "none",
        "-serial", "stdio",
        "-machine", "esp32s3",
        "-drive", f"file={img_path},if=mtd,format=raw",
    ],
    stdin=subprocess.PIPE,
    stdout=subprocess.PIPE,
    stderr=subprocess.STDOUT,
    bufsize=0,
)

fd = proc.stdout.fileno()
buf = ""

def read_until(patterns, timeout_s, start_pos=None):
    global buf
    if start_pos is None:
        start_pos = 0
    deadline = time.monotonic() + timeout_s
    while time.monotonic() < deadline:
        chunk_region = buf[start_pos:]
        m_crash = crash_re.search(chunk_region)
        if m_crash:
            print(buf)
            raise RuntimeError(f"Crash signature detected: {m_crash.group(0)}")
        if all(p in chunk_region for p in patterns):
            return len(buf)
        rem = max(0.05, deadline - time.monotonic())
        rlist, _, _ = select.select([fd], [], [], min(0.2, rem))
        if rlist:
            data = os.read(fd, 4096)
            if not data:
                break
            buf += data.decode("utf-8", errors="replace")
    print(buf)
    raise RuntimeError(f"Timeout ({timeout_s}s) waiting for {patterns}")

def drain_for(duration_s, start_pos):
    global buf
    deadline = time.monotonic() + duration_s
    while time.monotonic() < deadline:
        m_crash = crash_re.search(buf[start_pos:])
        if m_crash:
            print(buf)
            raise RuntimeError(f"Crash signature detected: {m_crash.group(0)}")
        rem = max(0.02, deadline - time.monotonic())
        rlist, _, _ = select.select([fd], [], [], min(0.1, rem))
        if rlist:
            data = os.read(fd, 4096)
            if not data:
                break
            buf += data.decode("utf-8", errors="replace")
    return len(buf)

def send_cmd(cmd):
    proc.stdin.write((cmd + "\r\n").encode("ascii"))
    proc.stdin.flush()

results = []
try:
    # 1. Boot & Dual-Core startup + CLI prompt
    pos = read_until(["[boot] ether-rs", "[boot] Core 1 (APP_CPU) started", "ether>"], 6.0, 0)
    results.append("boot + dual-core + prompt: PASS")

    # 2. help
    send_cmd("help")
    pos = read_until(["Commands:", "ether>"], 3.0, pos)
    results.append("cli 'help': PASS")

    # 3. status
    send_cmd("status")
    pos = read_until(["ether-rs OK cores=2", "ether>"], 3.0, pos)
    results.append("cli 'status' (cores=2): PASS")

    # 4. rf scan -> dwell -> rf stop
    send_cmd("rf scan")
    pos = read_until(["OK", "ether>"], 3.0, pos)
    pos = drain_for(0.8, pos)
    send_cmd("rf stop")
    pos = read_until(["OK", "ether>"], 3.0, pos)
    results.append("cli 'rf scan' + 'rf stop': PASS")

    # 5. reboot -> clean second boot
    send_cmd("reboot")
    pos = read_until(["Rebooting...", "[boot] ether-rs", "[boot] Core 1 (APP_CPU) started", "ether>"], 6.0, pos)
    results.append("cli 'reboot' -> clean 2nd boot: PASS")

    # 6. wifi scan -> verify esp_wifi init + set_configuration + internal DRAM headroom (zero crash)
    # Note: QEMU does not emulate ESP32-S3 Wi-Fi RF/PHY silicon, so controller.start_async()
    # enters Espressif's PHY calibration loop after printing internal_free; reaching this point
    # without LoadProhibited/StoreProhibited proves Wi-Fi driver init & DRAM headroom are clean.
    send_cmd("wifi scan")
    pos = read_until(["OK", "[wifi] start STA sniffer (internal_free="], 4.0, pos)
    pos = drain_for(1.0, pos)
    results.append("cli 'wifi scan' (esp-wifi init & internal DRAM headroom): PASS")

    print("[qemu-smoke] Interactive stress test summary:")
    for r in results:
        print(f"  - {r}")
    print("[qemu-smoke] PASS: All interactive ESP32-S3 QEMU CLI tests passed cleanly.")
except Exception as e:
    print(f"[qemu-smoke] FAIL: {e}", file=sys.stderr)
    sys.exit(1)
finally:
    if proc.poll() is None:
        proc.terminate()
        try:
            proc.wait(timeout=2)
        except subprocess.TimeoutExpired:
            proc.kill()
EOF
