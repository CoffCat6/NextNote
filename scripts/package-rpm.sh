#!/usr/bin/env bash
# Linux rpm 打包（跨平台适配 Batch 6）。
# 依赖：rpmbuild（Fedora: sudo dnf install rpm-build）。
set -euo pipefail
cd "$(dirname "$0")/.."

VERSION=$(grep -m1 '^version' Cargo.toml | sed 's/.*"\(.*\)".*/\1/')
ARCH=$(uname -m)

cargo build --release -p nn-app

RPMDIR="$PWD/target/rpm"
mkdir -p "$RPMDIR"/{BUILD,RPMS,SOURCES,SPECS,SRPMS}
sed "s/@VERSION@/$VERSION/g" scripts/nextnote.spec > "$RPMDIR/SPECS/nextnote.spec"
cp target/release/nextnote "$RPMDIR/SOURCES/"
# TODO(M3)：assets 目录尚未建立——assets/nextnote.desktop 与 assets/nextnote.svg 补齐后再运行本脚本。
cp assets/nextnote.desktop "$RPMDIR/SOURCES/"
cp assets/nextnote.svg "$RPMDIR/SOURCES/"

rpmbuild -bb --define "_topdir $RPMDIR" "$RPMDIR/SPECS/nextnote.spec"
echo "产物：$RPMDIR/RPMS/$ARCH/nextnote-$VERSION-1.$ARCH.rpm"
