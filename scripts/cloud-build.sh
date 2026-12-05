#!/bin/sh
set -eu

report_resources() {
    printf '\nBuild resources at '
    date -u '+%Y-%m-%dT%H:%M:%SZ'
    for metric in memory.current memory.peak memory.max memory.events cpu.max; do
        if [ -r "/sys/fs/cgroup/$metric" ]; then
            printf '%s: ' "$metric"
            tr '\n' ' ' < "/sys/fs/cgroup/$metric"
            printf '\n'
        fi
    done
    df -Pk .
}

report_resources
(
    while sleep 15; do
        report_resources
    done
) &
monitor_pid=$!
trap 'kill "$monitor_pid" 2>/dev/null || true' EXIT

npm ci
npm run build
cargo build --release --locked --features fixtures --jobs 4
