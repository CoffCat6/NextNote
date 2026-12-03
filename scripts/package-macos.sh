#!/usr/bin/env bash
# macOS .app bundle 打包（跨平台适配 Batch 6）。
# 签名/公证未启用时产物可本地运行；分发需 Apple Developer 账号
# （方案 §6 决策点 2，未拍板前保持占位）。
# 用法：CODESIGN_ID="Developer ID Application: ..." ./scripts/package-macos.sh
set -euo pipefail
cd "$(dirname "$0")/.."

APP="NextNote.app"
VERSION=$(grep -m1 '^version' Cargo.toml | sed 's/.*"\(.*\)".*/\1/')

rm -rf "target/${APP}"
mkdir -p "target/${APP}/Contents/MacOS" "target/${APP}/Contents/Resources"

# 双架构（有对应 target 已安装时）或当前架构
if rustup target list --installed | grep -q aarch64-apple-darwin && rustup target list --installed | grep -q x86_64-apple-darwin; then
    cargo build --release -p nn-app --target aarch64-apple-darwin
    cargo build --release -p nn-app --target x86_64-apple-darwin
    lipo -create \
        target/aarch64-apple-darwin/release/nextnote \
        target/x86_64-apple-darwin/release/nextnote \
        -output "target/${APP}/Contents/MacOS/NextNote"
else
    cargo build --release -p nn-app
    cp target/release/nextnote "target/${APP}/Contents/MacOS/NextNote"
fi

sed "s/@VERSION@/$VERSION/g" scripts/Info.plist.in > "target/${APP}/Contents/Info.plist"
# macOS 图标：magick 支持则生成 .icns，否则回退携带 svg + png
if magick assets/nextnote.png "target/${APP}/Contents/Resources/nextnote.icns" 2>/dev/null; then
    echo "已生成 nextnote.icns"
else
    cp assets/nextnote.svg "target/${APP}/Contents/Resources/nextnote.svg"
    cp assets/nextnote.png "target/${APP}/Contents/Resources/nextnote.png"
    echo "magick 不支持 icns，回退携带 svg + png"
fi

if [[ -n "${CODESIGN_ID:-}" ]]; then
    codesign --deep --force --options runtime \
        --sign "$CODESIGN_ID" "target/${APP}"
    echo "已签名。公证（xcrun notarytool submit）请按需执行。"
fi

echo "产物：target/${APP}"

# tar.gz 归档（CI 上传与分发用；本地运行仍直接使用 .app）
tar -czf "target/NextNote-${VERSION}.app.tar.gz" -C target "${APP}"
echo "产物：target/NextNote-${VERSION}.app.tar.gz"
