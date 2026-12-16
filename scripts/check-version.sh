#!/usr/bin/env bash
# 校验版本号在各处保持一致。
#
# 唯一来源：根 Cargo.toml 的 [workspace.package].version。
# 派生位置必须与之一致：
#   * Cargo.lock 中各 workspace crate 的 version
#   * assets/metainfo/*.metainfo.xml 内含 <release version="...">（及 date 与 CHANGELOG 一致）
#   * 根 CHANGELOG.md 的 "## [x.y.z]" 标题
#   * assets/changelog.md 的 "## x.y.z" 标题（cargo-deb 引用）
#   * scripts/nextnote.spec 保留 @VERSION@ 占位符（由 package-rpm.sh 用 sed 注入）
#
# 用法：scripts/check-version.sh
# 退出码：0 全部一致；1 有不一致（打印明细）。
set -euo pipefail
cd "$(dirname "$0")/.."

fail=0
err() { echo "✗ $*" >&2; fail=1; }
ok()  { echo "✓ $*"; }

# 1) 唯一来源
VERSION=$(grep -m1 -E '^version[[:space:]]*=' Cargo.toml | sed 's/.*"\(.*\)".*/\1/' || true)
if [ -z "${VERSION:-}" ]; then
    err "无法从根 Cargo.toml 解析 [workspace.package].version"
    exit 1
fi
ok "Cargo.toml 版本 = $VERSION"

# 2) 各 workspace crate 必须继承版本，并收集 crate 名（供 Cargo.lock 校验）
crate_names=""
for manifest in crates/*/Cargo.toml; do
    [ -f "$manifest" ] || continue
    if ! grep -qE '^version\.workspace[[:space:]]*=[[:space:]]*true' "$manifest"; then
        err "$manifest 未使用 version.workspace = true（版本将从这里漂移）"
    fi
    name=$(grep -m1 -E '^name[[:space:]]*=' "$manifest" | sed 's/.*"\(.*\)".*/\1/')
    [ -n "$name" ] && crate_names="${crate_names}|${name}"
done
crate_names="${crate_names#|}"

# 3) Cargo.lock 中各 workspace crate 的 version 应与之一致
if [ -f Cargo.lock ] && [ -n "$crate_names" ]; then
    lock_bad=$(awk -v want="$VERSION" -v names="$crate_names" '
        BEGIN { n=split(names, arr, "|"); for (i = 1; i <= n; i++) want_set[arr[i]] = 1 }
        /^name = / {
            name=$0; gsub(/[",]/, "", name); sub(/^name = /, "", name); cur=name
        }
        /^version = / && (cur in want_set) {
            v=$0; gsub(/[",]/, "", v); sub(/^version = /, "", v)
            if (v != want) print "    " cur " = " v
        }
    ' Cargo.lock)
    if [ -n "$lock_bad" ]; then
        err "Cargo.lock 版本与 $VERSION 不一致："
        printf '%s\n' "$lock_bad" >&2
    else
        ok "Cargo.lock workspace crate 版本一致"
    fi
else
    err "缺少 Cargo.lock 或未发现 crates/*/Cargo.toml"
fi

# 4) metainfo <release version="...">（版本与日期）
metainfo=$(ls assets/metainfo/*.metainfo.xml 2>/dev/null | head -1 || true)
meta_date=""
if [ -n "${metainfo:-}" ]; then
    if grep -qF "version=\"$VERSION\"" "$metainfo"; then
        ok "metainfo 含 release version=$VERSION"
    else
        err "metainfo 无 <release version=\"$VERSION\">"
    fi
    # 取该版本所在行上的日期（若有）。
    meta_date=$(grep -F "version=\"$VERSION\"" "$metainfo" \
        | grep -oE '[0-9]{4}-[0-9]{2}-[0-9]{2}' | head -1 || true)
else
    err "未找到 assets/metainfo/*.metainfo.xml"
fi

# 5) CHANGELOG.md 与 assets/changelog.md 的条目标题
for f in CHANGELOG.md assets/changelog.md; do
    if [ -f "$f" ] && { grep -qF "## [$VERSION]" "$f" || grep -qF "## $VERSION" "$f"; }; then
        ok "$f 含 $VERSION 条目"
    else
        err "$f 缺少 '## [$VERSION]' 条目"
    fi
done

# 5b) metainfo 日期与根 CHANGELOG 标题日期一致性（两者都存在时才校验）
cl_date=$(grep -F "$VERSION" CHANGELOG.md 2>/dev/null \
    | grep -oE '[0-9]{4}-[0-9]{2}-[0-9]{2}' | head -1 || true)
if [ -n "${meta_date:-}" ] && [ -n "${cl_date:-}" ]; then
    if [ "$meta_date" = "$cl_date" ]; then
        ok "metainfo 日期与 CHANGELOG 一致（$cl_date）"
    else
        err "metainfo 日期 $meta_date 与 CHANGELOG 日期 $cl_date 不一致"
    fi
fi

# 6) rpm spec 模板必须保留 @VERSION@ 占位符（由 package-rpm.sh 注入）
if grep -q '@VERSION@' scripts/nextnote.spec; then
    ok "nextnote.spec 保留 @VERSION@ 占位符"
else
    err "nextnote.spec 缺少 @VERSION@ 占位符，package-rpm.sh 无法注入版本"
fi

if [ "$fail" -ne 0 ]; then
    echo "" >&2
    echo "版本一致性校验失败：请把上述各处统一为 $VERSION。" >&2
    exit 1
fi
echo ""
echo "全部一致：版本 $VERSION。"
