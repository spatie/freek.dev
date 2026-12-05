#!/bin/sh
set -eu

npm ci
npm run build
cargo build --release --locked --features fixtures --jobs 4
