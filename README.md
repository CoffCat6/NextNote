# NextNote

> 本地优先、GPU 加速的多语言文本 / 代码编辑器 —— 基于 Rust + GPUI。

🚧 **当前状态：M0 完成，M1 进行中**。编辑器核心（行式、多语言语法高亮、完整 IME）、
查找替换、保存链路（原子写 / 自动保存 / 崩溃恢复）与设置持久化已可用；
多标签、滚动条与设置面板已可用；软换行待补。

姊妹项目：[NextMD](https://github.com/CoffCat6/NextMD)（Markdown 所见即所得编辑器）。
NextNote 复用其平台层、文件监视、主题、单行输入组件与编辑引擎，但面向不同的编辑模型（行式而非块式）。

## 快速开始

```bash
cargo run --release -p nn-app -- <文件路径>   # 打开文件
cargo run --release -p nn-app -- a.md b.rs    # 多文件 → 多个标签
cargo run --release -p nn-app                 # 内置演示文本

NN_SELFTEST=/tmp/report.txt cargo run --release -p nn-app   # 27 项真实窗口自测
NN_FIND=关键字 cargo run --release -p nn-app -- <文件>      # 启动即打开查找面板
```

## 当前能力

| 类别 | 能力 |
|---|---|
| 滚动条 | 编辑器右侧悬浮细滚动条：拖动滑块 / 点击轨道 / 滚轮同步，滑块大小按内容比例计算 |
| 设置 | `Ctrl+,` 模态面板：主题模式与亮/暗主题、字体 / 字号 / 行高、Tab、行号、自动保存档位、会话恢复；即时生效并落盘 |
| 菜单 / 快捷键 | 自绘菜单栏（文件 / 编辑 / 视图 / 帮助），菜单项与快捷键共用动作派发链路 |
| 标签 | 多标签（每标签独立编辑器 / 撤销栈 / 滚动位置）、点击或 Ctrl+Tab 切换、Ctrl+W 关闭、Ctrl+N 新建、Ctrl+O 打开、Ctrl+Shift+S 另存为；会话恢复全部标签与光标 |
| 编辑 | 光标 / 选区（字素级，含 CJK 与 emoji）、撞销重做（事务化，800ms 成组）、智能配对括号、自动缩进、缩进 / 反缩进、行上下移 / 复制行、词移动 |
| 中文输入 | 完整 `EntityInputHandler` 实现：组词下划线、候选框跟随光标、Wayland / X11 双路径 |
| 高亮 | syntect 增量状态缓存（逐行缓存 `ParseState + HighlightState`，编辑后从编辑行截断）；41 种语言注册表（扩展名 / shebang / 魔法头判定） |
| 查找替换 | 大小写 / 全词 / 正则（含 `$1` 反向引用）/ 保留大小写；匹配高亮、循环导航、单次 / 全部替换（可撤销） |
| 编码 | BOM → UTF-8 严格校验 → chardetng 嗅探（GBK / Big5 / Shift-JIS）→ Latin-1 兜底；读写按原编码还原 |
| 持久化 | 原子写盘（临时文件 → fsync → rename，Windows 退避重试）、按标签防抖自动保存与崩溃恢复快照、启动「恢复 / 丢弃」对话框、最近文件、关窗会话 |
| 外观 | 13 套主题（7 暗 6 亮）按 id 解析、跟随系统亮暗、字体 / 字号 / 行高 / 行号开关 |

## 常用快捷键

| 操作 | 快捷键 |
|---|---|
| 新建 / 打开 / 保存 / 另存为 | `Ctrl+N` / `Ctrl+O` / `Ctrl+S` / `Ctrl+Shift+S` |
| 关闭标签 / 退出 | `Ctrl+W` / `Ctrl+Q` |
| 切换标签 | `Ctrl+Tab` / `Ctrl+Shift+Tab` |
| 设置 | `Ctrl+,` |
| 菜单 | `Alt+F` / `Alt+E` / `Alt+V` / `Alt+H` |
| 查找 / 下一个 / 上一个 | `Ctrl+F` / `F3` / `Shift+F3` |
| 撤销 / 重做 / 全选 | `Ctrl+Z` / `Ctrl+Y` / `Ctrl+A` |
| 放大 / 缩小字号 | `Ctrl+=` / `Ctrl+-` |

## 架构

```text
crates/
├── nn-core/     # Rope 文本缓冲、行坐标、编码检测、语言判定、换行符模型（纯逻辑）
├── nn-engine/   # 光标 / 选区、事务撤销、查找替换、编辑命令（纯逻辑）
├── nn-platform/ # 三平台路径约定、文件名校验、路径比较键（纯 std）
├── nn-ui/       # GPUI 隔离层：主题、滚动条、单行输入 + IME、CodeEditor（含增量高亮）
└── nn-app/      # 入口、键位、文件编排、标签模型、设置与存储、文件监视、单实例
```

依赖原则：`nn-core` / `nn-engine` / `nn-platform` 不依赖 GPUI，可完整 headless 测试。
GPUI 的使用被隔离在 `nn-ui` / `nn-app`。

## 测试

```bash
cargo test --workspace                          # 171 个单元测试
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all -- --check
```

测试分两轨，缺一不可：

- **`#[gpui::test]`**（headless，进 CI）：在测试上下文里派发真实 keystroke，
  验证「按键 → keymap → 输入处理器 → 引擎 → 文档」的逻辑正确性
- **`NN_SELFTEST`**（真实窗口，本机）：验证「窗口真的把输入处理器挂上了」。
  headless 测试全绿但窗口不可用的情况真实发生过，故两者并存

## 文档

- [项目计划书](docs/项目计划书.md) —— 定位、复用分析、技术选型、里程碑
- [M0 决策记录](docs/决策记录.md) —— 双轨验证实测数据、编辑器核心拍板、gpui 集成经验

## 许可证

MIT OR Apache-2.0
