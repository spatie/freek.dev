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
    if [ -r /sys/fs/cgroup/memory.stat ]; then
        awk '$1 ~ /^(anon|file|shmem|slab|file_dirty|file_writeback|inactive_file|active_file)$/ { printf "%s=%s ", $1, $2 } END { print "" }' /sys/fs/cgroup/memory.stat
    fi
    ps -eo rss,comm --sort=-rss | head -8
    for directory in . "${CARGO_HOME:-$HOME/.cargo}" "${CARGO_TARGET_DIR:-target}" "${RUSTUP_HOME:-$HOME/.rustup}"; do
        if [ -d "$directory" ]; then
            printf 'Filesystem for %s:\n' "$directory"
            df -Pk "$directory"
            du -sk "$directory" || true
        fi
    done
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
cargo build --release --locked --features fixtures --jobs 2
