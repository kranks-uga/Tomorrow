#!/usr/bin/bash
set -euo pipefail

# UEFI-образ флешки без гибридного ISO.
#
# Некоторые прошивки (в т.ч. Gigabyte AORUS) не дочитывают гибридный ISO от
# grub-mkrescue: GRUB получает I/O error на середине файла ядра. Здесь GRUB,
# ядро и initrd лежат в обычном FAT32-разделе с MBR — такой носитель прошивки
# читают без сюрпризов.
#
#   ./make-usb.sh [размер_МБ] [файл-образ]
#
# По умолчанию: 128 МБ, tomorrow-usb.img.
# Запись: sudo dd if=tomorrow-usb.img of=/dev/sdX bs=4M conv=fsync status=progress

SIZE_MB="${1:-128}"
OUT="${2:-tomorrow-usb.img}"
START=2048          # 1 МиБ — выравнивание раздела
SECTOR=512

KERNEL=target/x86_64-unknown-none/debug/tomorrow
INITRD=initrd.tar

for f in "$KERNEL" "$INITRD"; do
    [ -f "$f" ] || { echo "нет $f — сначала ./make.sh" >&2; exit 1; }
done

for t in grub-mkstandalone mkfs.fat mcopy mmd python3; do
    command -v "$t" >/dev/null || {
        echo "нужен $t (пакеты grub, dosfstools, mtools)" >&2
        exit 1
    }
done

WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT

cat > "$WORK/grub.cfg" <<'EOF'
set timeout=0
set default=0

insmod all_video
insmod multiboot2

search --no-floppy --file --set=root /boot/tomorrow.elf

menuentry "Tomorrow OS" {
    multiboot2 /boot/tomorrow.elf
    module2 /boot/initrd.tar "initrd"
    boot
}
EOF

grub-mkstandalone \
    -O x86_64-efi \
    -o "$WORK/BOOTX64.EFI" \
    --install-modules="part_msdos part_gpt fat iso9660 normal search search_fs_file search_fs_uuid multiboot2 all_video efi_gop video_bochs video_cirrus" \
    --locales="" --fonts="" --themes="" \
    --modules="part_msdos fat normal search search_fs_file multiboot2 all_video" \
    "boot/grub/grub.cfg=$WORK/grub.cfg"

rm -f "$OUT"
dd if=/dev/zero of="$OUT" bs=1M count="$SIZE_MB" status=none

# MBR: одна активная партиция типа 0xEF (EFI System) на весь остаток образа
python3 - "$OUT" "$START" <<'PY'
import os, struct, sys

path, start = sys.argv[1], int(sys.argv[2])
total = os.path.getsize(path) // 512
size = total - start

with open(path, 'r+b') as f:
    mbr = bytearray(512)
    mbr[510:512] = b'\x55\xaa'
    entry = bytearray(16)
    entry[0] = 0x80                 # bootable
    entry[4] = 0xEF                 # EFI System Partition
    struct.pack_into('<I', entry, 8, start)
    struct.pack_into('<I', entry, 12, size)
    mbr[446:462] = entry
    f.write(mbr)
PY

mkfs.fat --offset="$START" -F 32 -n TOMORROW "$OUT" >/dev/null

FAT="$OUT@@$((START * SECTOR))"
mmd -i "$FAT" ::/EFI ::/EFI/BOOT ::/boot
mcopy -i "$FAT" "$WORK/BOOTX64.EFI" ::/EFI/BOOT/BOOTX64.EFI
mcopy -i "$FAT" "$KERNEL" ::/boot/tomorrow.elf
mcopy -i "$FAT" "$INITRD" ::/boot/initrd.tar

echo "готово: $OUT ($(du -h "$OUT" | cut -f1))"
echo "запись: sudo dd if=$OUT of=/dev/sdX bs=4M conv=fsync status=progress"
