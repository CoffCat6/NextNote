#!/usr/bin/env bash
# Linux AppImage 打包（跨平台适配 Batch 6）。
# 依赖：curl（首次自动下载 appimagetool）。
# 注意：AppDir 根的 .desktop Exec 需指向 AppRun 内路径，
# linuxdeploy 约定由其重写；产物为 x86_64。
set -euo pipefail
cd "$(dirname "$0")/.."

APPDIR=target/AppDir
VERSION=$(grep -m1 '^version' Cargo.toml | sed 's/.*"\(.*\)".*/\1/')

rm -rf "$APPDIR"
mkdir -p "$APPDIR"/usr/bin "$APPDIR"/usr/share/applications "$APPDIR"/usr/share/icons/hicolor/scalable/apps

cargo build --release -p nn-app
cp target/release/nextnote "$APPDIR/usr/bin/"
cp assets/nextnote.desktop "$APPDIR/usr/share/applications/"
# appimagetool 要求 desktop 文件在 AppDir 根目录
cp assets/nextnote.desktop "$APPDIR/nextnote.desktop"
mkdir -p "$APPDIR"/usr/share/icons/hicolor
for s in 16 22 24 32 48 64 128 256; do
    mkdir -p "$APPDIR/usr/share/icons/hicolor/${s}x${s}/apps"
    cp "assets/icons/hicolor/${s}x${s}/nextnote.png" \
        "$APPDIR/usr/share/icons/hicolor/${s}x${s}/apps/nextnote.png"
done
mkdir -p "$APPDIR/usr/share/icons/hicolor/scalable/apps"
cp assets/nextnote.svg "$APPDIR/usr/share/icons/hicolor/scalable/apps/"
mkdir -p "$APPDIR/usr/share/metainfo"
cp assets/metainfo/io.github.CoffCat6.NextNote.metainfo.xml "$APPDIR/usr/share/metainfo/"

# AppRun 启动器（appimagetool 必需；Exec 由其改写为 AppRun）
cat > "$APPDIR/AppRun" <<'EOF'
#!/bin/sh
HERE="$(dirname "$(readlink -f "${0}")")"
exec "$HERE/usr/bin/nextnote" "$@"
EOF
chmod +x "$APPDIR/AppRun"
# AppDir 根目录放 256 图标：appimagetool 据此生成 .DirIcon
cp assets/icons/hicolor/256x256/nextnote.png "$APPDIR/nextnote.png"
# AppImage 由其他用户运行：全部可读、目录可进入
chmod -R a+rX "$APPDIR"

APPIMAGETOOL=target/appimagetool-x86_64.AppImage
if [ ! -f "$APPIMAGETOOL" ]; then
    curl -L --fail -o "$APPIMAGETOOL" \
        https://github.com/AppImage/appimagetool/releases/download/continuous/appimagetool-x86_64.AppImage
fi
chmod +x "$APPIMAGETOOL"

"$APPIMAGETOOL" "$APPDIR" "target/nextnote-$VERSION-x86_64.AppImage"
echo "产物：target/nextnote-$VERSION-x86_64.AppImage"
