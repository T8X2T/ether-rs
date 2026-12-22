#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

if [[ -d "${HOME}/.local/espressif-qemu/qemu/bin" ]]; then
    export PATH="${HOME}/.local/espressif-qemu/qemu/bin:${PATH}"
fi

RUN_QEMU="auto"
for arg in "$@"; do
    case "$arg" in
        --qemu)
            RUN_QEMU="force"
            ;;
        --no-qemu)
            RUN_QEMU="skip"
            ;;
        *)
            echo "Usage: $0 [--qemu | --no-qemu]"
            exit 2
            ;;
    esac
done

echo "============================================================"
echo "[1/6] Host Unit Tests (aarch64-apple-darwin)"
echo "============================================================"
cargo +stable test --target aarch64-apple-darwin --quiet

echo ""
echo "============================================================"
echo "[2/6] Static Runtime-Panic & Concurrency Safety Audit"
echo "============================================================"
python3 - <<'EOF'
import os, re, sys

def strip_cfg_test(lines):
    out = []
    i = 0
    n = len(lines)
    while i < n:
        line = lines[i]
        if re.match(r'^\s*#\[cfg\(test\)\]', line):
            i += 1
            while i < n and lines[i].lstrip().startswith('#['):
                i += 1
            if i >= n:
                break
            depth = 0
            saw_brace = False
            while i < n:
                l = lines[i]
                depth += l.count('{') - l.count('}')
                if '{' in l:
                    saw_brace = True
                i += 1
                if saw_brace and depth <= 0:
                    break
                if not saw_brace and ';' in l:
                    break
            continue
        out.append((i + 1, line))
        i += 1
    return out

rx_noop = re.compile(r'\bNoopRawMutex\b')
rx_block_on = re.compile(r'\bblock_on\s*\(')
rx_timer = re.compile(r'\b(?:with_timeout|Timer::after|Timer::at)\b')
rx_todo = re.compile(r'\b(?:todo|unimplemented)!\s*\(')
rx_panic = re.compile(r'\bpanic!\s*\(')
rx_unwrap = re.compile(r'\.(?:unwrap|expect)\s*\(')
rx_vm_expect = re.compile(r'\bself\.expect\s*\(')

errors = []

for root, dirs, files in os.walk("src"):
    dirs.sort()
    for f in sorted(files):
        if not f.endswith(".rs") or f == "tests.rs":
            continue
        p = os.path.join(root, f)
        with open(p, "r", encoding="utf-8") as fh:
            raw_lines = fh.readlines()
        non_test = strip_cfg_test(raw_lines)
        allow_boot_expect = (p == "src/main.rs" or p.startswith("src/boards/"))

        for idx, (lineno, line) in enumerate(non_test):
            stripped = line.lstrip()
            if stripped.startswith("//"):
                continue
            if rx_noop.search(line):
                errors.append(f"{p}:{lineno}: forbidden NoopRawMutex: {stripped.strip()}")
            if rx_todo.search(line):
                errors.append(f"{p}:{lineno}: forbidden todo!/unimplemented!: {stripped.strip()}")
            if rx_panic.search(line):
                errors.append(f"{p}:{lineno}: forbidden panic!: {stripped.strip()}")
            if rx_block_on.search(line):
                window = "".join(l for _, l in non_test[idx:idx + 5])
                if rx_timer.search(window):
                    errors.append(f"{p}:{lineno}: forbidden Timer/with_timeout inside block_on: {stripped.strip()}")
            if not allow_boot_expect and rx_unwrap.search(line) and not rx_vm_expect.search(line):
                errors.append(f"{p}:{lineno}: forbidden runtime unwrap()/expect(): {stripped.strip()}")

if errors:
    print("Static safety audit FAILED:")
    for e in errors:
        print(f"  - {e}")
    sys.exit(1)

print("Static safety audit PASSED (0 NoopRawMutex, 0 block_on+Timer, 0 todo!/panic!, 0 runtime unwrap/expect).")
EOF

echo ""
echo "============================================================"
echo "[3/6] Full Release Link (Both Board Profiles)"
echo "============================================================"
echo "-> Building board-minimal-esp32s3..."
cargo build --release --no-default-features --features board-minimal-esp32s3
echo "-> Building board-t-embed-cc1101 (default)..."
cargo build --release

echo ""
echo "============================================================"
echo "[4/6] DRAM / Flash Size Report (board-t-embed-cc1101)"
echo "============================================================"
ELF_PATH="$ROOT_DIR/target/xtensa-esp32s3-none-elf/release/ether-rs"
SIZE_BIN=""
if command -v xtensa-esp32s3-elf-size >/dev/null 2>&1; then
    SIZE_BIN="$(command -v xtensa-esp32s3-elf-size)"
else
    SIZE_BIN="$(find "${HOME}/.rustup/toolchains/esp" -name "xtensa-esp32s3-elf-size" 2>/dev/null | head -n 1 || true)"
fi

if [[ -n "$SIZE_BIN" ]]; then
    "$SIZE_BIN" -A "$ELF_PATH" | grep -E "section|\.text|\.rodata|\.data|\.bss|\.stack|\.dram2_uninit|Total"
elif command -v llvm-size >/dev/null 2>&1; then
    llvm-size -A "$ELF_PATH" | grep -E "section|\.text|\.rodata|\.data|\.bss|\.stack|\.dram2_uninit|Total"
else
    echo "[size] xtensa-esp32s3-elf-size / llvm-size not found; skipping section report."
fi

OBJDUMP_BIN=""
if command -v xtensa-esp32s3-elf-objdump >/dev/null 2>&1; then
    OBJDUMP_BIN="$(command -v xtensa-esp32s3-elf-objdump)"
else
    OBJDUMP_BIN="$(find "${HOME}/.rustup/toolchains/esp" -name "xtensa-esp32s3-elf-objdump" 2>/dev/null | head -n 1 || true)"
fi

if [[ -n "$OBJDUMP_BIN" ]]; then
    echo "-> Checking Xtensa stack-frame limits (regular <= 3072 B, task-root <= 7168 B)..."
    python3 - "$OBJDUMP_BIN" "$SIZE_BIN" "$ELF_PATH" <<'EOF'
import re, subprocess, sys

objdump_bin, size_bin, elf_path = sys.argv[1], sys.argv[2], sys.argv[3]
MAX_REGULAR_BYTES = 3072
MAX_TASK_ROOT_BYTES = 7168
MIN_CORE0_STACK_BYTES = 8192

if size_bin:
    size_out = subprocess.check_output([size_bin, "-A", elf_path], text=True)
    for line in size_out.splitlines():
        parts = line.split()
        if len(parts) >= 2 and parts[0] == ".stack":
            core0_stack = int(parts[1])
            if core0_stack < MIN_CORE0_STACK_BYTES:
                print(f"[stack-gate] FAIL: Core 0 .stack is {core0_stack} B (< {MIN_CORE0_STACK_BYTES} B)")
                sys.exit(1)

proc = subprocess.Popen([objdump_bin, "-d", elf_path], stdout=subprocess.PIPE, text=True)
cur_fn = None
fn_prologue_checked = False
frames = []
for line in proc.stdout:
    m = re.match(r"^[0-9a-f]+ <([^>]+)>:", line)
    if m:
        cur_fn = m.group(1)
        fn_prologue_checked = False
        continue
    if cur_fn is not None and not fn_prologue_checked:
        fn_prologue_checked = True
        if "ether_rs" not in cur_fn:
            continue
        m_entry = re.search(r"entry\ta1,\s*(0x[0-9a-fA-F]+|[0-9]+)", line)
        if m_entry:
            val = int(m_entry.group(1), 0)
            frames.append((val, cur_fn))
proc.wait()

frames.sort(reverse=True)
print("Top 10 largest ether_rs:: Xtensa stack frames:")
for val, fn in frames[:10]:
    print(f"  {val:6d} B  {fn}")

failures = []
for val, fn in frames:
    is_task_root = ("___" in fn and "_task_task" in fn) or ("UninitCell" in fn and "write_in_place" in fn)
    limit = MAX_TASK_ROOT_BYTES if is_task_root else MAX_REGULAR_BYTES
    if val > limit:
        kind = "task-root" if is_task_root else "regular"
        failures.append(f"{val} B > {limit} B ({kind}): {fn}")

if failures:
    print("[stack-gate] FAIL: Stack frame limit exceeded:")
    for f in failures:
        print(f"  - {f}")
    sys.exit(1)

print("[stack-gate] PASSED (all ether_rs:: stack frames within safe Core 0 / Core 1 bounds).")
EOF
else
    echo "[stack-gate] xtensa-esp32s3-elf-objdump not found; skipping stack-frame gate."
fi

echo ""
echo "============================================================"
echo "[5/6] Strict Clippy (-D warnings, Both Board Profiles)"
echo "============================================================"
cargo clippy --release -- -D warnings
cargo clippy --release --no-default-features --features board-minimal-esp32s3 -- -D warnings

echo ""
echo "============================================================"
echo "[6/6] Optional QEMU ESP32-S3 Boot Smoke Test"
echo "============================================================"
if [[ "$RUN_QEMU" == "skip" ]]; then
    echo "[qemu] Skipped (--no-qemu)."
elif [[ "$RUN_QEMU" == "force" ]]; then
    "$ROOT_DIR/scripts/qemu_smoke.sh" "$ELF_PATH"
else
    if command -v qemu-system-xtensa >/dev/null 2>&1 && qemu-system-xtensa -machine help 2>/dev/null | grep -qw "esp32s3"; then
        "$ROOT_DIR/scripts/qemu_smoke.sh" "$ELF_PATH"
    else
        echo "[qemu] Espressif qemu-system-xtensa (-machine esp32s3) not installed; skipping smoke test."
        echo "[qemu] Install from https://github.com/espressif/qemu/releases and re-run with '--qemu'."
    fi
fi

echo ""
echo "============================================================"
echo "ALL VERIFICATION STAGES PASSED!"
echo "============================================================"
