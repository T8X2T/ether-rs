#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
if [[ -d "${HOME}/.local/espressif-qemu/qemu/bin" ]]; then
    export PATH="${HOME}/.local/espressif-qemu/qemu/bin:${PATH}"
fi
ELF_PATH="${1:-$ROOT_DIR/target/xtensa-esp32s3-none-elf/release/ether-rs}"
BOOT_SECS="${QEMU_BOOT_SECS:-6}"

if ! command -v qemu-system-xtensa >/dev/null 2>&1; then
    echo "[qemu-smoke] qemu-system-xtensa not found in PATH."
    echo "[qemu-smoke] Install Espressif QEMU (esp32s3 support) via ESP-IDF tools or GitHub releases:"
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
LOG_PATH="$TMP_DIR/uart.log"
trap 'rm -rf "$TMP_DIR"' EXIT

echo "[qemu-smoke] Merging 16 MiB ESP32-S3 flash image from $ELF_PATH..."
espflash save-image --chip esp32s3 --merge --flash-size 16mb "$ELF_PATH" "$IMG_PATH" >/dev/null

echo "[qemu-smoke] Booting ESP32-S3 in QEMU for ${BOOT_SECS}s..."
qemu-system-xtensa \
    -nographic \
    -machine esp32s3 \
    -drive "file=${IMG_PATH},if=mtd,format=raw" \
    >"$LOG_PATH" 2>&1 &
QEMU_PID=$!

sleep "$BOOT_SECS"
if kill -0 "$QEMU_PID" 2>/dev/null; then
    kill "$QEMU_PID" 2>/dev/null || true
    wait "$QEMU_PID" 2>/dev/null || true
fi

echo "[qemu-smoke] Captured UART output:"
cat "$LOG_PATH"

if grep -Eq "PANIC|Guru Meditation|Backtrace|abort\(\)" "$LOG_PATH"; then
    echo "[qemu-smoke] FAIL: Crash/panic signature detected in QEMU UART output!"
    exit 1
fi

if grep -Eq "\[boot\] ether-rs|ether-rs" "$LOG_PATH"; then
    echo "[qemu-smoke] PASS: ESP32-S3 booted cleanly without panic."
    exit 0
fi

echo "[qemu-smoke] FAIL: Expected '[boot] ether-rs' banner not observed within ${BOOT_SECS}s."
exit 1
