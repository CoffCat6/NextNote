#!/usr/bin/env bash
# Linux deb 打包（跨平台适配 Batch 6）。
# 依赖：cargo-deb（cargo install cargo-deb）。
# 元数据在 crates/nn-app/Cargo.toml 的 [package.metadata.deb] 维护。
# 图标与 desktop 入口见 assets/（cargo-deb assets 段自动安装）。
set -euo pipefail
cd "$(dirname "$0")/.."

cargo install cargo-deb --locked 2>/dev/null || true
cargo deb -p nn-app --output target/debian

echo "产物：target/debian/*.deb"
