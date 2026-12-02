#!/bin/sh
# Release build for Debian 12 (glibc 2.36), inside a debian:12-based Rust
# container so the binary runs on the LXC (the 512 MB LXC is too small to
# compile on). Output: target/release/oche. Same as the release workflow.
set -eu
cd "$(dirname "$0")/.."
docker run --rm \
  -v "$PWD":/src -w /src \
  -v oche-cargo-registry:/usr/local/cargo/registry \
  -e SQLX_OFFLINE=true \
  rust:1-bookworm \
  sh -c 'cargo build --release --locked && strip target/release/oche'
ls -lh target/release/oche
