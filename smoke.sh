#!/usr/bin/env bash
set -euo pipefail

# Смоук-тест: грузим уже собранный tomorrow.iso headless, читаем serial и
# проверяем маркеры загрузки. Гонять перед прошивкой флешки:
#   ./make.sh && ./smoke.sh

OVMF_CANDIDATES=(
    /usr/share/edk2/x64/OVMF.4m.fd        # Arch
    /usr/share/ovmf/OVMF.fd               # Debian/Ubuntu
    /usr/share/OVMF/OVMF.fd
    /usr/share/edk2/ovmf/OVMF_CODE.fd     # Fedora
)

OVMF=""
for f in "${OVMF_CANDIDATES[@]}"; do
    if [ -f "$f" ]; then
        OVMF="$f"
        break
    fi
done

if [ -z "$OVMF" ]; then
    echo "OVMF не найден. Установи edk2-ovmf (Arch/Fedora) или ovmf (Debian/Ubuntu)." >&2
    exit 1
fi

if [ ! -f tomorrow.iso ]; then
    echo "tomorrow.iso не найден — сначала ./make.sh" >&2
    exit 1
fi

LOG=/tmp/opencode/smoke-serial.log
: > "$LOG"

# timeout сам завершает QEMU: гость не выключается по таймеру.
timeout -s TERM 12s qemu-system-x86_64 \
    -machine q35 \
    -bios "$OVMF" \
    -cdrom tomorrow.iso \
    -m 256M \
    -display none \
    -monitor none \
    -serial "file:$LOG" >/dev/null 2>&1 || true

missing=0
for marker in 'Tomorrow OS' 'HEAP ok' 'Scheduler ok'; do
    if ! grep -q "$marker" "$LOG"; then
        echo "smoke: нет маркера '$marker' в $LOG" >&2
        missing=1
    fi
done

if grep -q 'PANIC' "$LOG"; then
    echo "smoke: паника в serial-логе:" >&2
    cat "$LOG" >&2
    exit 1
fi

if [ "$missing" -ne 0 ]; then
    cat "$LOG" >&2
    exit 1
fi

echo "smoke ok: $(grep -c . "$LOG") строк в serial"
