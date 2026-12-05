#!/bin/sh
set -eu

if [ -r /sys/fs/cgroup/memory.max ]; then
    printf 'Build memory limit (bytes): '
    cat /sys/fs/cgroup/memory.max
fi

npm ci
npm run build
cargo build --release --locked --features fixtures --jobs 4
