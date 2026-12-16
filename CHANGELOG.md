# 更新日志

本项目的所有重要变更都记录在此文件。格式参考
[Keep a Changelog](https://keepachangelog.com/zh-CN/1.1.0/)，版本号遵循
[语义化版本](https://semver.org/lang/zh-CN/)。

> 版本号以根 `Cargo.toml` 的 `[workspace.package].version` 为唯一来源；
> `scripts/check-version.sh` 会校验它与 `Cargo.lock`、metainfo、本文件及各打包脚本模板保持同步。

## [0.1.0] - 2026-12-16

首个可分发版本（M1 MVP + 工具箱）。

### 新增

- **编辑器核心**：基于 Rope 的增量文档模型，行式编辑、多光标、撤销/重做事务、
  括号匹配跳转、智能行首、按词/按行删除等编辑手感。
- **多标签**：标签页、未保存脏标记、崩溃恢复草稿、原子保存。
- **语法高亮**：41 种语言，Syntect 增量高亮；超过 4MB 的文件自动降级为纯文本（状态栏提示）。
- **中文输入法**：完整 IME（UTF-16 ↔ 字节偏移转换），逐平台验证。
- **查找 / 替换**：支持大小写、全字、正则、保留大小写、选区内查找，查找结果高亮与导航。
- **编码与换行**：编码检测与切换（重新加载 / 仅设保存编码）、CRLF/LF 检测与转换。
- **全局搜索**：跨文件搜索与替换、include/exclude glob、结果预览与跳转。
- **Git 面板**：状态、暂存/取消、提交、差异视图、文件历史（`--follow`）、合并冲突处理、
  删除未跟踪文件、annotated tag。
- **开发者工具箱**：JSON / 正则 / 时间戳 / 哈希 / UUID / diff / 颜色 / JWT / Cron / YAML / Base64。
- **界面**：13 套主题、命令面板、转到符号、快速打开、About、快捷键参考、Zen 模式、
  持久状态栏、Toast 通知、导航历史、关闭文件夹。
- **视觉规范**：统一的设计令牌（圆角 / 字号 / 行高 / 间距）与 WCAG 对比度校验。
- **打包**：deb / rpm / AppImage / Flatpak 描述 / macOS `.app` / Windows 便携 zip，
  CI 三门禁（fmt / clippy / test）+ xvfb 真实窗口自测 + 纯逻辑基准。

### 已知取舍

- macOS / Windows 未签名：首次打开需绕过 Gatekeeper / SmartScreen。
- Windows 文件关联为「打开方式」而非默认程序。
- LSP / 调试 / 终端 / 插件为明确非目标。

[0.1.0]: https://github.com/CoffCat6/NextNote/releases/tag/v0.1.0
