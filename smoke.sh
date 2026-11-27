#!/usr/bin/bash
set -euo pipefail

# Полная проверка: сборка + headless-прогон. Для CI: `./smoke.sh`.
# `./run.sh --smoke` можно звать отдельно, если ISO уже собран.

SCRIPT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
cd "$SCRIPT_DIR"

# Временные логи теста — в переопределяемый TMPDIR (в окружении это /tmp/opencode).
if [ -d /tmp/opencode ]; then
    export TMPDIR="${TMPDIR:-/tmp/opencode}"
fi

cleanup() {
    status="${1:-$?}"
    trap - EXIT INT TERM
    if [ -n "${SMOKE_PID:-}" ] && kill -0 "$SMOKE_PID" 2>/dev/null; then
        kill "$SMOKE_PID" 2>/dev/null || true
        wait "$SMOKE_PID" 2>/dev/null || true
    fi
    exit "$status"
}
trap 'cleanup $?' EXIT
trap 'cleanup 130' INT
trap 'cleanup 143' TERM

# Проверка отрицательного сценария: тест обязан уметь падать.
python3 "$SCRIPT_DIR/smoke_test.py" --self-test

./make.sh

timeout --kill-after=5s 180s ./run.sh --smoke &
SMOKE_PID=$!
wait "$SMOKE_PID"
