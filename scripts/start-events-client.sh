#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
# Compatibility entry point. Configuration and process launch are Rust-owned.
exec cargo run --quiet -p edda-launch -- --workspace "$PWD" events -- "$@"
