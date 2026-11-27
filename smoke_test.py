#!/usr/bin/env python3
"""Headless smoke-тест Tomorrow OS.

Запускается через `./run.sh --smoke`; `./smoke.sh` дополнительно собирает образ.
Сравниваются только маркеры в serial-логе (и порядок их появления), а не весь
лог: мусор BIOS/UEFI и тайминги в проверку не попадают.
"""
from __future__ import annotations

import argparse
import re
import shutil
import signal
import socket
import subprocess
import sys
import tempfile
import time
from pathlib import Path

PROMPT = "User@Tomorrow>"
BOOT_TIMEOUT = 60.0
CMD_TIMEOUT = 20.0
POWEROFF_TIMEOUT = 20.0
TOTAL_TIMEOUT = 150.0


class SmokeFailure(Exception):
    pass


def normalize(raw: str) -> str:
    """Приводим serial-лог к `\n`, чтобы CRLF не ломали маркеры."""
    return raw.replace("\r\n", "\n").replace("\r", "\n")


def expect_sequence(text: str, markers: list[str], pos: int = 0) -> int:
    """Ищем маркеры строго по порядку; отсутствующий — ошибка теста."""
    for marker in markers:
        idx = text.find(marker, pos)
        if idx < 0:
            raise SmokeFailure(f"маркер не найден: {marker!r}")
        pos = idx + len(marker)
    return pos


def self_test() -> None:
    """Демонстрация того, что тест умеет падать (без QEMU)."""
    sample = normalize("a\r\nUser@Tomorrow> b\r\n")
    assert sample == "a\nUser@Tomorrow> b\n", "нормализация CRLF сломана"
    expect_sequence(sample, ["a", "User@Tomorrow>"])
    try:
        expect_sequence(sample, ["a", "ЭТОГО-МАРКЕРА-НЕТ"])
    except SmokeFailure:
        return
    raise SmokeFailure("self-test: отсутствующий маркер не вызвал ошибку")


def keys_for(command: str) -> str:
    """Команда шелла → последовательность клавиш для QEMU `sendkey`."""
    parts: list[str] = []
    for ch in command.strip():
        if ch == " ":
            parts.append("spc")
        elif ch in "\n\t":
            parts.append("ret")
        elif ch.isalnum():
            parts.append(ch.lower())
        else:
            raise SmokeFailure(f"неподдерживаемый символ в команде: {ch!r}")
    return "-".join(parts) + "-ret"


class Monitor:
    def __init__(self, path: Path) -> None:
        self.path = path
        self.sock: socket.socket | None = None

    def connect(self, timeout: float = 15.0) -> None:
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            try:
                sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
                sock.connect(str(self.path))
                self.sock = sock
                return
            except OSError:
                time.sleep(0.1)
        raise SmokeFailure("QEMU monitor не подключился")

    def send(self, command: str) -> None:
        if self.sock is None:
            raise SmokeFailure("monitor не подключён")
        self.sock.sendall(f"sendkey {keys_for(command)}\n".encode())

    def close(self) -> None:
        if self.sock is not None:
            self.sock.close()
            self.sock = None


class Smoke:
    def __init__(self, ovmf: Path, iso: Path) -> None:
        self.ovmf = ovmf
        self.iso = iso
        self.tmp = Path(tempfile.mkdtemp(prefix="tomorrow-smoke-"))
        self.log = self.tmp / "serial.log"
        self.monitor_path = self.tmp / "monitor.sock"
        self.qemu_stderr = self.tmp / "qemu.stderr"
        self.qemu: subprocess.Popen | None = None
        self.monitor = Monitor(self.monitor_path)
        self.pos = 0
        self.deadline = time.monotonic() + TOTAL_TIMEOUT

    # --- низкий уровень -------------------------------------------------
    def text(self) -> str:
        # Лог маленький: перечитываем целиком, чтобы позиции в нормализованной
        # строке оставались стабильными при добавлении новых данных.
        return normalize(self.log.read_text(encoding="utf-8", errors="replace"))

    def wait(self, marker: str, timeout: float = CMD_TIMEOUT) -> int:
        deadline = min(time.monotonic() + timeout, self.deadline)
        while time.monotonic() < deadline:
            idx = self.text().find(marker, self.pos)
            if idx >= 0:
                self.pos = idx + len(marker)
                return self.pos
            if self.qemu is not None and self.qemu.poll() is not None:
                raise SmokeFailure(f"QEMU завершился раньше маркера {marker!r}")
            time.sleep(0.1)
        raise SmokeFailure(f"таймаут ожидания маркера {marker!r}")

    def sync(self) -> None:
        self.wait(PROMPT, 10.0)

    def command(self, command: str, markers: list[str], timeout: float = CMD_TIMEOUT) -> None:
        # Предыдущая команда уже сьела своё приглашение — ждём только её вывод.
        self.monitor.send(command)
        for marker in markers:
            self.wait(marker, timeout)
        self.sync()

    def parse_number(self) -> int:
        match = re.match(r"\d+", self.text()[self.pos :])
        if match is None:
            raise SmokeFailure("число после маркера не найдено")
        self.pos += len(match.group(0))
        return int(match.group(0))

    # --- проверки -------------------------------------------------------
    def mem(self) -> int:
        self.monitor.send("mem")
        self.wait("free pages: ")
        pages = self.parse_number()
        self.sync()
        return pages

    def ps(self, expected_total: int) -> None:
        start = self.pos
        self.monitor.send("ps")
        self.wait("PID  STATE")
        self.wait("total: ")
        total = self.parse_number()
        if total != expected_total:
            raise SmokeFailure(f"ps: total={total}, ждали {expected_total}")
        if "dead" in self.text()[start : self.pos].lower():
            raise SmokeFailure("ps: найден процесс в состоянии dead (зомби)")
        self.sync()

    def spawn(self, name: str) -> int:
        self.monitor.send(f"spawn {name}")
        self.wait("spawned pid ")
        return self.parse_number()

    def run(self) -> None:
        qemu_bin = shutil.which("qemu-system-x86_64")
        if qemu_bin is None:
            raise SmokeFailure("qemu-system-x86_64 не найден")

        cmd = [
            qemu_bin,
            "-machine", "q35",
            "-bios", str(self.ovmf),
            "-cdrom", str(self.iso),
            "-m", "256M",
            "-display", "none",
            "-serial", f"file:{self.log}",
            "-monitor", f"unix:{self.monitor_path},server,nowait",
            "-no-reboot",
        ]
        with self.qemu_stderr.open("wb") as err:
            self.qemu = subprocess.Popen(
                cmd, stdout=subprocess.DEVNULL, stderr=err
            )
            self.monitor.connect()
            self.wait(PROMPT, BOOT_TIMEOUT)

            baseline = self.mem()
            self.command("help", ["kill <pid>"])

            # exit: слот должен исчезать, память — возвращаться к базовой.
            for _ in range(3):
                self.spawn("y")
                self.wait("y done", 15.0)
                self.ps(2)
                if self.mem() != baseline:
                    raise SmokeFailure("mem не вернулась к базовому значению после exit")

            # kill: мёртвый процесс не живёт до следующего тика и не утекает.
            victim = self.spawn("a")
            self.command(f"kill {victim}", [f"killed pid {victim}"])
            self.ps(2)
            if self.mem() != baseline:
                raise SmokeFailure("mem не вернулась к базовому значению после kill")
            self.command(f"kill {victim}", ["no such pid"])

            # yield/ACCESS: регрессия syscall-пути после reap.
            self.spawn("p")
            self.wait("p1 0", 15.0)
            self.wait("p6 -13", 15.0)
            self.ps(2)
            if self.mem() != baseline:
                raise SmokeFailure("mem не вернулась к базовому значению после spawn p")

            self.monitor.send("poweroff")
            self.wait("powering off...")
            deadline = min(time.monotonic() + POWEROFF_TIMEOUT, self.deadline)
            while self.qemu.poll() is None and time.monotonic() < deadline:
                time.sleep(0.1)
            if self.qemu.poll() is None:
                raise SmokeFailure("QEMU не вышел после poweroff")

        print(f"SMOKE OK: serial-лог: {self.log}")

    def cleanup(self, failed: bool) -> None:
        self.monitor.close()
        if self.qemu is not None and self.qemu.poll() is None:
            self.qemu.terminate()
            try:
                self.qemu.wait(timeout=5)
            except subprocess.TimeoutExpired:
                self.qemu.kill()
                self.qemu.wait()
        if failed:
            print(f"SMOKE FAIL: serial-лог: {self.log}", file=sys.stderr)
            try:
                print("\n".join(self.text().splitlines()[-30:]), file=sys.stderr)
            except OSError:
                pass
            if self.qemu_stderr.exists():
                print(f"QEMU stderr: {self.qemu_stderr}", file=sys.stderr)


def main() -> int:
    parser = argparse.ArgumentParser(description="smoke-тест Tomorrow OS")
    parser.add_argument("--self-test", action="store_true", help="проверить, что тест умеет падать")
    parser.add_argument("ovmf", nargs="?", type=Path)
    parser.add_argument("iso", nargs="?", type=Path)
    args = parser.parse_args()

    if args.self_test:
        self_test()
        print("SELF-TEST OK: отсутствующий маркер обнаружен как ошибка")
        return 0
    if args.ovmf is None or args.iso is None:
        parser.error("нужны пути к OVMF и tomorrow.iso")

    def on_signal(signum: int, _frame: object) -> None:
        raise SmokeFailure(f"получен сигнал {signum}")

    signal.signal(signal.SIGTERM, on_signal)
    signal.signal(signal.SIGINT, on_signal)

    smoke = Smoke(args.ovmf, args.iso)
    failed = False
    try:
        smoke.run()
    except (SmokeFailure, OSError) as exc:
        failed = True
        print(f"SMOKE FAIL: {exc}", file=sys.stderr)
    finally:
        smoke.cleanup(failed)
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
