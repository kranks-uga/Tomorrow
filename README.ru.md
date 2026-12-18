<p align="center">
  <img src="docs/banner.png" alt="Tomorrow OS" width="100%">
</p>

# Tomorrow OS

[English](README.md) | **Русский**

Экспериментальная x86-64 операционная система на Rust (no_std) с гибридной моделью прав (capability grants + Unix DAC), изоляцией адресных пространств процессов и частичной совместимостью номеров syscall с Linux x86-64.

**Автор идеи:** Kirill Repin

---

## Концепция

Большинство ОС проверяют права при входе в систему, но дальше процесс получает привилегии «навсегда». Tomorrow строится на другом принципе: **каждое действие проверяется индивидуально**.

### Права доступа

Права хранятся в ядре и привязаны одновременно к двум сторонам:

- **субъект** — пользователь или процесс, который что-то запрашивает
- **объект** — файл, устройство или ресурс, к которому обращаются

Только если права субъекта и допустимые права объекта пересекаются — действие разрешается. Это похоже на мандатный контроль доступа (MAC), но реализованный на уровне ядра с явными масками для каждой сущности.

### Compartment-изоляция

Процессы объединяются в **команды** (compartments) — изолированные группы, которые не видят и не могут напрямую влиять друг на друга. Взаимодействие с остальной системой — только через **брокеров**: специальные процессы-посредники, которые явно определены в ядре и проверяют каждый запрос.

```
 ┌─────────────────┐     ┌─────────────────┐
 │  Compartment A  │     │  Compartment B  │
 │  proc1  proc2   │     │  proc3  proc4   │
 └────────┬────────┘     └─────────┬───────┘
          │   только через брокера │
          └──────────┬─────────────┘
                ┌────▼─────┐
                │  Broker  │  ← проверяет права,
                │          │    передаёт только
                └──────────┘    разрешённые данные
```

> **Статус:** изоляция адресных пространств (свой PML4 на процесс) и проверка
> syscall по маске уже реализованы. Compartment-ы, брокеры и поля
> `domain`/`token` — целевая модель, пока не реализованная.

### Linux ABI совместимость

Номера базовых системных вызовов совпадают с Linux x86-64. Цель — запускать
существующие Linux-бинарники без перекомпиляции. Пока совпадают только номера:
сигнатуры свои (например, `open(path_ptr, path_len, flags)`), поэтому
бинарии Linux ещё не запускаются; подробности — в
[`md/plan-os.md`](md/plan-os.md), трек F.

---

## Возможности

| Компонент | Статус |
|-----------|--------|
| Multiboot2 boot (GRUB2) | готово |
| Higher-half kernel (`0xFFFF800000000000`) | готово |
| PMM — bitmap физических страниц (до 8 GB) | готово |
| VMM — 4-уровневые таблицы страниц (4 KB), свой PML4 на процесс | готово |
| Heap — free-list аллокатор (first-fit) | готово |
| IDT + APIC (Local + IO APIC via ACPI MADT) | готово |
| TSS + GDT (kernel/user сегменты) | готово |
| Round-robin планировщик (до 64 процессов) | готово |
| Контекст-свитч через прерывание таймера | готово |
| Userspace ring-3 (iretq) | готово |
| SYSCALL/SYSRET (MSR-based) | готово |
| PS/2 клавиатура | готово |
| Framebuffer-консоль + PSF-шрифт + скролл по строке | готово |
| PCI/PCIe enumeration (MCFG) | готово |
| xHCI USB (драйвер + USB-клавиатура) | готово |
| Интерактивный шелл | готово |
| Управление процессами из шелла (spawn/kill) | готово |
| initrd — загрузка модулей через GRUB | готово |
| RAM FS (ramfs) — inode на `Arc`, создание и запись файлов | готово |
| Файловые syscalls — fd-таблица процесса, open/read/close | готово |
| Unix DAC `rwx` (`uid/gid/mode`) поверх capability grants | готово |
| `access` / `chmod`, `ls -l`, `chmod` / `chown` в шелле | готово |
| ACPI shutdown / reboot | готово |
| Serial COM1 — boot-лог, паники и зеркало консоли в UART | готово |

### Команды шелла

| Команда | Описание |
|---------|----------|
| `help` | список команд |
| `clear` / `cls` | очистить экран |
| `echo <текст>` | вывести текст |
| `ticks` | показать счётчик таймерных тиков |
| `ps` | список процессов |
| `spawn <a\|b\|f\|w\|x\|r\|y\|p>` | демо-процесс (`f`/`w` читают и пишут `hello.txt`, `x` проверяет grants, `p` — матрицу DAC `rwx`, `r` — unlink, `y` — yield) |
| `kill <pid>` | завершить процесс |
| `mem` | статистика памяти |
| `module` | список загруженных модулей |
| `ls [-l]` | содержимое RAM FS; `-l` — режим, uid, gid, размер |
| `chmod <octal> <файл>` | сменить `rwx`-режим (например `chmod 666 hello.txt`) |
| `chown <uid> <gid> <файл>` | сменить владельца |
| `cat <файл>` | вывести файл |
| `write <файл> <данные>` | записать данные в файл |
| `touch <файл>` | создать пустой файл |
| `rm <файл>` | удалить файл |
| `reboot` | перезагрузить систему |
| `shutdown` / `poweroff` | выключить систему (ACPI) |

### Системные вызовы

| № | Название | Аргументы / описание |
|---|----------|----------|
| 0 | `SYS_READ` | fd, buf, len — прочитать из файла, 0 = конец файла |
| 1 | `SYS_WRITE` | fd, buf, len — fd 1 = консоль |
| 2 | `SYS_OPEN` | path, len, flags — открыть файл ramfs, возвращает fd |
| 3 | `SYS_CLOSE` | fd — закрыть файл |
| 21 | `SYS_ACCESS` | path, len, mode — проверить `R/W/X/F_OK` без открытия |
| 24 | `SYS_YIELD` | уступить процессор |
| 60 | `SYS_EXIT` | завершить процесс |
| 90 | `SYS_CHMOD` | path, len, mode — сменить `rwx` (владелец или root) |

Ошибки возвращаются как в Linux: отрицательное `-errno` (`EACCES`, `EPERM`, `EBADF`, `ENOENT`, `EFAULT`, …).
Каждому процессу разрешён только набор syscalls из его маски (`syscall_mask`).
Доступ к файлу требует **двух** разрешений: grant у процесса и Unix DAC
`rwx` на inode; подробности — в [`md/syscalls.md`](md/syscalls.md).

---

## Требования

- Linux (Ubuntu/Debian, Arch, Fedora)
- Rust nightly
- `grub-mkrescue`, `xorriso`, `gcc`, `nasm`
- `grub-mkstandalone`, `mkfs.fat` (dosfstools), `mtools` — для образа флешки (`make-usb.sh`)
- `qemu-system-x86_64` + OVMF (UEFI-прошивка) — для запуска в эмуляторе

Автоматическая установка:
```bash
./setup.sh
```

---

## Сборка

```bash
./make.sh
```

Собирает ELF-ядро через `cargo` и упаковывает его в загрузочный ISO-образ `tomorrow.iso`.

Если Rust установлен из пакетов дистрибутива (stable, без rustup), `make.sh`
сам включит `RUSTC_BOOTSTRAP=1` для nightly-флагов `-Zbuild-std`.

### Образ флешки для реального ПК

```bash
./make-usb.sh
```

Не компилирует ядро заново, а берёт уже собранное
`target/x86_64-unknown-none/debug/tomorrow` (поэтому сначала нужен `./make.sh`)
и упаковывает его в `tomorrow-usb.img`: MBR + один FAT32-раздел (тип EFI System)
с `EFI/BOOT/BOOTX64.EFI` (GRUB standalone), `boot/tomorrow.elf` и
`boot/initrd.tar`.

Гибридный `tomorrow.iso` (ISO9660 + GPT + HFS+ + El Torito) некоторые прошивки,
например Gigabyte AORUS, не дочитывают: GRUB получает I/O error на середине
файла ядра. Простой FAT32-образ без гибридной разметки на таком железе грузится.
Для QEMU (`./run.sh`, `./smoke.sh`) по-прежнему используется `tomorrow.iso`.

### Запуск в QEMU

```bash
./run.sh
```

Скрипт запускает QEMU с UEFI (OVMF) и чипсетом q35:

```bash
qemu-system-x86_64 \
    -machine q35 \
    -bios /usr/share/edk2/x64/OVMF.4m.fd \
    -cdrom tomorrow.iso \
    -m 256M \
    -serial stdio
```

**Почему UEFI обязателен:** ядро включает APIC через таблицу XSDT (ACPI 2.0).
SeaBIOS, который QEMU использует по умолчанию, отдаёт только ACPI 1.0 —
APIC не поднимается, прерываний нет, клавиатура и таймер не работают.
`q35` нужен для PCIe (таблица MCFG) — без него не находится xHCI.

Если QEMU собран без GTK, `run.sh` откроет экран через VNC:
`vncviewer ::1:5900`. Окно напрямую — пакет `qemu-ui-gtk` (Arch/Fedora)
или `qemu-system-gui` (Debian/Ubuntu).

### Тесты

```bash
cd host-tests && cargo test   # чистая логика: free-list, DAC, USTAR
./smoke.sh                    # сборка + headless-прогон (для CI)
./run.sh --smoke              # только прогон, если ISO уже собран
```

`host-tests` подключает модули прямо из `src/`, поэтому проверяет тот же код,
что идёт в ядро. Для проверки ядра без сборки ISO есть алиасы
`cargo kcheck` / `cargo kbuild`. Подробности — [`host-tests/README.md`](host-tests/README.md).

Тест поднимает QEMU без GUI, ждёт приглашение шелла, гонит команды через
монитор QEMU и проверяет **маркеры** в serial-логе, а не весь лог: help,
`spawn y` (exit), `kill`, `spawn p` (DAC/yield), отсутствие зомби в `ps`
и возврат `free pages` к базовому значению. `\r\n` нормализуется.
Есть таймаут с `trap`/`kill` и проверка отрицательного сценария
(`smoke_test.py --self-test`): тест обязан уметь падать. Лог неудачного
прогона печатается в stderr. Логи кладутся в
`/tmp/TomorrowLog/tomorrow-smoke-*/serial.log` (путь меняется через
`SMOKE_TMPDIR`). Нужен `python3`.

### Запись на реальное железо

```bash
./load.sh                # возьмёт tomorrow-usb.img (если есть), иначе tomorrow.iso
./load.sh tomorrow.iso   # или явно указать образ
```

Скрипт покажет список дисков и запишет выбранный образ через `dd` с `conv=fsync`.
Писать можно только на целый диск (не на раздел): на системный диск (где `/`)
и на диск со смонтированными разделами скрипт откажется писать, а перед записью
попросит подтверждение. **Внимательно проверь имя диска** — выбранный диск будет
полностью перезаписан.

Загружаться с флешки нужно в UEFI-режиме: в boot-menu выбирать пункт `UEFI: ...`,
не Legacy/CSM.

---

## Структура проекта

```
src/
  boot.s           — старт 32→64 бит, page tables, higher half
  boot.rs          — подключение boot.s через global_asm!
  main.rs          — kernel_main, парсинг Multiboot2/ACPI, scheduler
  pmm.rs           — физический менеджер памяти
  vmm.rs           — виртуальный менеджер памяти
  heap.rs          — free-list аллокатор кучи
  idt.rs           — дескрипторная таблица прерываний
  lapic.rs         — Local APIC
  ioapic.rs        — IO APIC
  pic.rs           — отключение PIC 8259
  hpet.rs          — HPET таймер
  tss.rs           — TSS + GDT
  process.rs       — структура процесса и контекста
  perm.rs          — Unix DAC: проверка rwx, owner/group/other
  scheduler.rs     — round-robin планировщик
  syscall.rs       — обработчик системных вызовов (open/access/chmod)
  syscall_entry.s  — вход/выход SYSCALL (MSR)
  timer.s          — обработчик прерывания таймера, context switch
  switch.s         — resume_context (единый путь возврата в ring-3)
  keyboard.rs      — PS/2 клавиатура
  keyboard.s       — ISR клавиатуры
  console.rs       — framebuffer-консоль + line discipline
  font.rs / font.psf — PSF-шрифт
  pci.rs           — поиск xHCI через MCFG/PCIe
  xhci.rs          — xHCI USB-контроллер и HID-клавиатура
  shell.rs         — интерактивный шелл с командами
  serial.rs        — COM1 (16550 UART): boot-лог, паники, unknown syscall
  ramfs.rs         — RAM-файловая система
boot/grub/grub.cfg — конфиг загрузчика (ядро + initrd)
initrd.tar         — начальный RAM-диск с пользовательскими модулями
md/               — подробная документация подсистем (см. раздел «Документация»)
```

---

## Документация

Подробные разборы подсистем лежат в каталоге [`md/`](md/):

| Документ | О чём |
|----------|-------|
| [`architecture.md`](md/architecture.md) | ядро целиком: загрузка, PMM/VMM/heap, IDT, APIC-таймер, TSS/GDT, процессы, планировщик, syscall |
| [`xhci.md`](md/xhci.md) | USB-стек: xHCI-контроллер, перечисление устройств, хабы/TT, HID-клавиатура |
| [`ramfs.md`](md/ramfs.md) | файловая система: initrd (tar) → heap, writable ramfs, метаданные inode, команды `ls/cat/write/touch/rm/chmod/chown` |
| [`console.md`](md/console.md) | вывод на экран: framebuffer, рендер PSF2-шрифта, API `Console` |
| [`shell.md`](md/shell.md) | ввод и шелл: клавиатура (PS/2 + USB), `on_char`, line discipline, диспетч команд |
| [`serial.md`](md/serial.md) | COM1: инициализация UART, `sprint!`/`sprintln!`, boot-лог и паники, чтение лога |

---

## Архитектура

Подробное описание всех подсистем — в [`md/architecture.md`](md/architecture.md).

Раскладка виртуальной памяти:

```
0xFFFF_FFFF_FFFF_FFFF  ┐
                       │  kernel space
0xFFFF_8000_0000_0000 ─┤  ядро, стеки, heap
       ...             │  non-canonical hole
0x0000_0200_0000_0000 ─┤  user code
0x0000_0100_0000_0000 ─┤  user stack
0x0000_0000_0000_0000  ┘
```

## Лицензия

Tomorrow OS распространяется под лицензией [GNU GPL v3.0 или более поздней версии](LICENSE) (`GPL-3.0-or-later`).
