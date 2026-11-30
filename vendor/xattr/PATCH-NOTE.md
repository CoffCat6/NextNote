# vendor/xattr —— 本地补丁说明

**来源**：crates.io `xattr v0.2.3`（由 gpui → gpui_http_client → zed-async-tar → xattr 传递引入）

**补丁内容**：`src/sys/mod.rs` 中平台宏生成的 `ENOATTR` 常量在 Linux/Android
分支改用 `libc::ENODATA`（同一 errno 值 61）。

**原因**：`xattr 0.2.3` 无条件引用 `libc::ENOATTR`，而新版 libc（0.2.19x 起的
Linux 分支）已移除该别名，导致 Linux 构建失败（E0425）。

**移除条件**：`zed-async-tar` 升级其 `xattr` 依赖（≥ 1.x 或修复版）后，
删除本目录与 workspace `Cargo.toml` 中的 `[patch.crates-io]` 段。

上游保留 MIT / Apache-2.0 原许可（见本目录 LICENSE-*）。
