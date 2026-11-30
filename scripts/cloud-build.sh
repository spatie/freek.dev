#!/bin/sh
set -eu

: "${PRIVATE_GITHUB_TOKEN:?Set PRIVATE_GITHUB_TOKEN with read access to the locked private packages}"
export GIT_TERMINAL_PROMPT=0
export CARGO_NET_GIT_FETCH_WITH_CLI=true
export GIT_CONFIG_COUNT=3
export GIT_CONFIG_KEY_0=credential.helper
export GIT_CONFIG_VALUE_0=
export GIT_CONFIG_KEY_1=credential.helper
export GIT_CONFIG_VALUE_1="!sh $(pwd)/scripts/git-credential.sh"
export GIT_CONFIG_KEY_2=credential.useHttpPath
export GIT_CONFIG_VALUE_2=true

npm ci
npm run build
cargo build --release --locked --features fixtures
