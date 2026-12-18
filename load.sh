#!/usr/bin/bash
set -euo pipefail

# Запись образа Tomorrow на флешку.
#
#   ./load.sh [образ]
#
# Без аргумента берётся tomorrow-usb.img (UEFI-флешка из ./make-usb.sh),
# а если его нет — tomorrow.iso (гибридный ISO из ./make.sh).
#
# Гибридный ISO некоторые прошивки не дочитывают — для реального ПК
# надёжнее ./make-usb.sh.

IMG="${1:-}"
if [ -z "$IMG" ]; then
    if [ -f tomorrow-usb.img ]; then
        IMG=tomorrow-usb.img
    else
        IMG=tomorrow.iso
    fi
fi

if [ ! -f "$IMG" ]; then
    echo "Ошибка: нет $IMG — сначала ./make.sh (и ./make-usb.sh для флешки)" >&2
    exit 1
fi

echo "Образ: $IMG ($(du -h "$IMG" | cut -f1))"
echo ""
echo "Доступные диски:"
lsblk -d -o NAME,SIZE,MODEL,TYPE | grep -v loop
echo ""
read -rp "Куда записать? (например sda): " DISK
TARGET="/dev/$DISK"

if [ ! -b "$TARGET" ]; then
    echo "Ошибка: $TARGET не найден (это не блочное устройство)" >&2
    exit 1
fi

if [ "$(lsblk -dno TYPE "$TARGET")" != "disk" ]; then
    echo "Ошибка: $TARGET — не целый диск. Укажите устройство (sda), а не раздел (sda1)" >&2
    exit 1
fi

ROOT_SRC="$(findmnt -no SOURCE / || true)"
if [ -n "$ROOT_SRC" ] && [[ "$ROOT_SRC" == "$TARGET"* ]]; then
    echo "Ошибка: $TARGET — системный диск (на нём корень /)" >&2
    exit 1
fi

if lsblk -no MOUNTPOINT "$TARGET" | grep -q .; then
    echo "Ошибка: на $TARGET есть смонтированные разделы — сначала отмонтируйте их" >&2
    exit 1
fi

echo ""
echo "Запись $IMG -> $TARGET"
read -rp "Все данные на $TARGET будут уничтожены. Продолжить? [y/N] " answer
case "$answer" in
    y|Y|yes|YES) ;;
    *) echo "Отменено."; exit 1 ;;
esac

sudo dd if="$IMG" of="$TARGET" bs=4M conv=fsync status=progress
sync
echo "Готово."
