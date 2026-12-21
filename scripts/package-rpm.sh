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
# assets/ 已就位（图标由 scripts/gen-icon.py 生成，hicolor PNG 各尺寸一并携带）。
cp assets/nextnote.desktop "$RPMDIR/SOURCES/"
cp assets/metainfo/io.github.CoffCat6.NextNote.metainfo.xml "$RPMDIR/SOURCES/"
mkdir -p "$RPMDIR"/SOURCES/icons/hicolor
for s in 16 22 24 32 48 64 128 256; do
    mkdir -p "$RPMDIR/SOURCES/icons/hicolor/${s}x${s}/apps"
    cp "assets/icons/hicolor/${s}x${s}/nextnote.png" \
        "$RPMDIR/SOURCES/icons/hicolor/${s}x${s}/apps/nextnote.png"
done
mkdir -p "$RPMDIR/SOURCES/icons/hicolor/scalable/apps"
cp assets/nextnote.svg "$RPMDIR/SOURCES/icons/hicolor/scalable/apps/nextnote.svg"

rpmbuild -bb --define "_topdir $RPMDIR" "$RPMDIR/SPECS/nextnote.spec"
echo "产物：$RPMDIR/RPMS/$ARCH/nextnote-$VERSION-1.$ARCH.rpm"
