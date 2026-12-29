#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
OUT="$ROOT/dist/agent"
export PATH="$HOME/.local/bin:$HOME/.cargo/bin:$PATH"

mkdir -p "$OUT"
cd "$ROOT"

echo "[1/5] macOS arm64 (aarch64-apple-darwin)"
cargo build --release -p kunai-agent --target aarch64-apple-darwin
cp target/aarch64-apple-darwin/release/kunai-agent "$OUT/kunai-agent-darwin-arm64"
chmod +x "$OUT/kunai-agent-darwin-arm64"

echo "[2/5] macOS amd64 (x86_64-apple-darwin)"
cargo build --release -p kunai-agent --target x86_64-apple-darwin
cp target/x86_64-apple-darwin/release/kunai-agent "$OUT/kunai-agent-darwin-amd64"
chmod +x "$OUT/kunai-agent-darwin-amd64"

echo "[3/5] Linux amd64 static (x86_64-unknown-linux-musl)"
cargo zigbuild --release -p kunai-agent --target x86_64-unknown-linux-musl
cp target/x86_64-unknown-linux-musl/release/kunai-agent "$OUT/kunai-agent-linux-amd64"
chmod +x "$OUT/kunai-agent-linux-amd64"

echo "[4/5] Linux arm64 static (aarch64-unknown-linux-musl)"
cargo zigbuild --release -p kunai-agent --target aarch64-unknown-linux-musl
cp target/aarch64-unknown-linux-musl/release/kunai-agent "$OUT/kunai-agent-linux-arm64"
chmod +x "$OUT/kunai-agent-linux-arm64"

echo "[5/5] Windows amd64 (x86_64-pc-windows-gnu)"
cargo zigbuild --release -p kunai-agent --target x86_64-pc-windows-gnu
cp target/x86_64-pc-windows-gnu/release/kunai-agent.exe "$OUT/kunai-agent-windows-amd64.exe"

(
  cd "$OUT"
  shasum -a 256 kunai-agent-* > SHA256SUMS.txt
)

ls -lh "$OUT"
cat "$OUT/SHA256SUMS.txt"
