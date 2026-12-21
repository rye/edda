#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
# Compatibility entry point. Configuration and process launch are Rust-owned.
# The clients need no dashboard build. Their own target directory keeps this from
# replacing a full `eddington` executable.
exec cargo run --quiet --target-dir target/clients -p eddington \
	--no-default-features --features clients -- --workspace "$PWD" events -- "$@"
