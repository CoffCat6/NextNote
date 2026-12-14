# NextNote Git 右侧面板设计方案

> 版本：v0.2　日期：2026-12-08
> **更新（2026-12-08）**：按用户要求，Git 面板从「编辑区右侧 dock」调整为**左侧栏 Git 分区**
> （活动栏三区：文件 / 大纲 / Git），复用侧栏宽度拖拽与会话持久化；下列 §2.1 布局图以本节更新为准。
> 目标：在编辑区右侧新增常驻、可调宽的 Git 管理面板，覆盖日常「看状态 → 暂存 → 提交」，
> 并为差异查看、历史、分支切换留出扩展位。

---

## 0. 一句话结论

用**系统 `git` 命令 + `--porcelain=v2 -z`** 作为数据源，逻辑层新增纯逻辑 crate `nn-git`
（模型 + 输出解析，零 GPUI），UI 层新增 `nn-app/src/git_panel.rs`，在 `main.rs` 的主
横向布局中插入第三个子项（左侧栏 | 编辑区 | 右侧 Git dock），后台执行复用全局搜索
已验证的「线程 + mpsc + `cx.spawn` 轮询 + 代次/取消」模式。

不引入 `git2` / `gix`：前者要链接 libgit2，破坏六渠道打包与「纯 Rust/零原生依赖」取向；
后者 API 仍在演进、依赖树大。Git CLI 与用户命令行行为完全一致，也天然覆盖 worktree /
submodule / CRLF 等边界。

---

## 1. 范围

### 1.1 v1 目标（P0）

- 识别工作区所在的 Git 仓库（向上找 `.git`），显示仓库名、当前分支、ahead/behind。
- 变更列表：分「已暂存 / 未暂存 / 未跟踪」三组，行级状态字母与颜色，点击打开文件。
- 单文件 / 全部：暂存、取消暂存、丢弃修改（二次确认）。
- 提交框：多行消息 + 提交按钮（无暂存或空消息时禁用），显示 git 错误。
- 手动刷新 + 打开面板 / 保存文件 / Git 操作后自动刷新。
- 无仓库、未安装 git、工作区干净、加载中、出错四种空态 / 状态。

### 1.2 P1 扩展

- 单文件差异查看（统一 diff、只读着色，默认在面板内展开）。
- 最近提交历史（默认 50 条），点击查看提交信息与改动文件。
- 分支切换 / 新建分支（有未提交改动时二次确认）。
- 文件行数增减徽章（+N/−M）。

### 1.3 P2 / 非目标

- **非目标（v1）**：合并冲突解决器、rebase 交互、submodule 管理、远程托管集成（PR）、
  GPG 签名 UI、LFS、push/pull/fetch 等网络操作、stash 管理。
- P2 备选：fetch/pull/push（需显式触发与进度 UI）、amend、stash、标签、提交图。

---

## 2. 交互与布局

### 2.1 位置

```
┌─ 菜单栏 ────────────────────────────────────────────────────────────┐
│ 标签栏 / 面包屑                                                      │
├──────────┬──────────────────────────────────────────────────────────┤
│ 活动栏   │                                                          │
│ 文件/大纲│                    编辑区 / 分屏                        │
│ / Git    │                                                          │
│ ├ 内容区 │                                                          │
│ │ Git面板│                                                          │
├──────────┴──────────────────────────────────────────────────────────┤
│ 状态栏                                                               │
└─────────────────────────────────────────────────────────────────────┘
```

- 作为左侧栏的第三个分区（文件 / 大纲 / Git），由活动栏 Git 图标或 `Ctrl+Shift+G` 切入。
- 分区内容占满侧栏内容区，宽度与拖拽沿用侧栏既有实现（160–480px）。
- 开关：同一快捷键再按一次收起侧栏；视图菜单「Git 面板」同样切到该分区。
- 启动时是否停在 Git 分区写入 `SessionState.git_panel_open`，下次启动恢复。

### 2.2 面板结构

```
┌ Git ───────────────────────── [刷新] [收起] ┐
│ main ↑2 ↓0   (分支 chip；detached/无仓库另显示) │
├──────────────────────────────────────────────┤
│ 提交消息  [多行输入框]                        │
│ [提交] (Ctrl+Enter)                           │
├──────────────────────────────────────────────┤
│ ▾ 已暂存 (3)                     [全部取消暂存] │
│   M  src/main.rs                              │
│   A  src/git_panel.rs                         │
│ ▾ 更改 (5)                        [全部暂存]   │
│   M  README.md          +12 −3   [暂存][丢弃] │
│   D  old.txt                     [暂存][丢弃] │
│ ▾ 未跟踪 (2)                                  │
│   ?  notes/todo.md               [暂存][删除] │
├──────────────────────────────────────────────┤
│ 历史 (P1)：最近提交折叠区                      │
└──────────────────────────────────────────────┘
```

- 列表行：状态字母（M/A/D/R/U/?）+ 相对路径（超长省略，tooltip 显示完整路径）。
- 悬停行显示操作按钮；点击行 = 在编辑区打开该文件。
- 底部 footer 显示最近一次错误 / 提示（如「已暂存 3 个文件」），可自动淡出。
- 加载中：头部细进度条或「读取中…」；大仓库截断时显示「仅显示前 N 项」。

> **更新（2026-12-14）· 历史行重设计**
>
> 排查发现「历史记录显示不清 / 内容被折叠」并非宽度不足，而是历史行渲染的三处缺陷：
> ① 行内三个操作图标（复制 / 拣选 / 还原）的容器漏写 `.flex()`，GPUI 裸 `div` 为 Block
> 布局，导致图标竖排、每行被撑高约 49px（更改分组头 `acts` 容器同一缺陷）；
> ② 提交主题用 `max_h(32px)+overflow_hidden` 硬裁、无省略号，长中文主题在第二行被字中截断；
> ③ 元信息行把哈希 / 作者·时间 / ref / ±统计 / 三图标挤在一行。
>
> 现行实现（方案 A）：主题行 = `line_clamp(2)+text_ellipsis()`（两行封顶、不裁字）+ 最多两枚
> ref 徽章（`HEAD ->` / `tag:` 去前缀、其余收 `+N`）；元信息行 = 短哈希 + 作者·短时间 + `+N`绿/`−M`红；
> 复制 / 拣选 / 还原 / 建分支移入**历史行右键菜单**，其中拣选、还原经确认弹窗（复用
> `GitConfirmKind`）；同时修复提交后历史不刷新、键盘上下不滚入视野、三视图共用滚动句柄、
> 选中行悬停褪色等问题。结论：8 类信息本可在 ~344px 行内宽（Git 内容列 360px）清晰呈现，
> 窄栏优化应优先做「减法 + 正确的 TextLayout」，而非继续加宽侧栏。

### 2.3 键盘

| 上下文 | 键 | 行为 |
|---|---|---|
| Root | `Ctrl+Shift+G` | 开关 Git 面板 |
| GitPanel | `↑` / `↓` | 列表选择 |
| GitPanel | `Enter` | 打开选中文件（焦点回编辑器） |
| GitPanel | `Ctrl+Enter` | 提交（焦点在消息框时同样生效） |
| GitPanel | `Space` | 暂存 / 取消暂存选中项 |
| GitPanel | `Delete` | 丢弃改动（弹确认） |
| GitPanel | `Esc` | 焦点回编辑器（不关闭面板） |

---

## 3. 架构

### 3.1 分层与目录

```
crates/
├── nn-git/                 # 新增：纯逻辑，零 GPUI
│   ├── src/lib.rs
│   ├── src/model.rs        # RepoStatus / FileEntry / BranchStatus / MergeState / LogEntry
│   ├── src/status.rs       # parse_status_v2(&[u8]) -> RepoStatus（纯函数）
│   ├── src/diff.rs         # parse_unified_diff(&str) -> Vec<DiffHunk/Line>
│   ├── src/log.rs          # parse_log(&[u8]) -> Vec<LogEntry>
│   ├── src/command.rs      # 参数构造：status/diff/log/stage/unstage/...（不执行）
│   └── src/error.rs
└── nn-app/
    ├── src/git_panel.rs    # 面板状态 + render + 动作（UI 不落盘）
    └── src/git_client.rs   # GitClient trait + CliGitClient（真正 spawn git）+ FakeGitClient（测试）
```

- `nn-git`：只依赖 std；解析器用固定输出 fixture 做 headless 单测。
- `GitClient` 抽象执行层：面板只依赖 trait；`#[gpui::test]` 用 `FakeGitClient` 驱动，
  不需要真实 git；`CliGitClient` 负责 `std::process::Command` 与环境变量。
- 备选：把解析器放进 `nn-tools/src/git_tools.rs`（与 `diff_tools.rs` 同处）。若希望
  少一个 crate 可选此方案；本方案倾向独立 `nn-git`，因为 Git 领域会持续长（differ/
  log/branch/conflict），且它不属于「工具箱」。

### 3.2 数据模型

```rust
pub struct RepoStatus {
    pub branch: BranchStatus,
    pub entries: Vec<FileEntry>,
    pub merge_state: MergeState, // None | Merge | Rebase | CherryPick | Revert | Bisect
    pub truncated: bool,
}

pub struct BranchStatus {
    pub head: Option<String>,     // 分支名；detached 时 None
    pub upstream: Option<String>,
    pub ahead: u32,
    pub behind: u32,
    pub detached: bool,
    pub unborn: bool,             // 新仓库尚无提交
}

pub struct FileEntry {
    pub path: PathBuf,
    pub orig_path: Option<PathBuf>, // rename/copy 的源路径
    pub index: Option<StatusKind>,  // X：暂存区状态
    pub worktree: Option<StatusKind>, // Y：工作区状态
}

pub enum StatusKind { Modified, Added, Deleted, Renamed, Copied, TypeChanged, Unmerged, Untracked, Ignored }
```

### 3.3 Git 命令（`CliGitClient`）

统一约束：

- 全部用 `git -C <root>`；**不经过 shell**，参数逐项传入 `Command`。
- 环境：`GIT_TERMINAL_PROMPT=0`、`GIT_ASKPASS=echo`、`GIT_PAGER=cat`、`PAGER=cat`、
  `LC_ALL=C`（稳定英文输出）；只读命令加 `GIT_OPTIONAL_LOCKS=0`；
  `-c core.quotepath=false`（路径不转义，配合 `-z` 更稳）。
- 读取命令无网络；v1 不执行 fetch/pull/push。

| 操作 | 命令 |
|---|---|
| 探测仓库根 | `rev-parse --show-toplevel` |
| 状态 | `status --porcelain=v2 --branch -z --untracked-files=normal` |
| 未暂存 diff | `diff --no-color --no-ext-diff --unified=3 -- <path>` |
| 已暂存 diff | `diff --cached --no-color --no-ext-diff --unified=3 -- <path>` |
| 历史 | `log -n 50 --no-color --format=%H%x1f%h%x1f%an%x1f%aI%x1f%s%x1e` |
| 分支列表 | `for-each-ref --format=%(refname:short)%x1f%(HEAD)%x1e refs/heads` |
| 暂存 | `add -A -- <path>` |
| 取消暂存 | `restore --staged -- <path>`（git < 2.23 回退 `reset -q HEAD -- <path>`） |
| 丢弃工作区改动 | `restore --worktree -- <path>`（回退 `checkout -- <path>`） |
| 删除未跟踪文件 | 应用侧 `std::fs::remove_file`（确认后），不调 `git clean` |
| 提交 | `commit -m <msg>`（整段消息作为单个 argv，无 shell 注入） |
| 切换分支 | `switch <name>`（回退 `checkout <name>`） |
| 新建分支 | `switch -c <name>` |

`status --porcelain=v2 -z` 解析要点（写测试用）：

- `# branch.oid/head/upstream`、`# branch.ab +N -M`（无 upstream 时无 ab 行）。
- `1 <XY> ... <path>`、`2 <XY> ... <Xscore> <path>\0<origPath>`（rename/copy）、
  `u <XY> ...`（冲突）、`? <path>`、`! <path>`。`-z` 下所有记录 NUL 分隔。
- X/Y 均为 `.` 表示无该项状态；`M/A/D/R/C/T/U` 映射到 `StatusKind`。

### 3.4 后台执行与状态机

```rust
pub struct GitPanelState {
    pub open: bool,
    pub width: f32,
    pub repo_root: Option<PathBuf>,
    pub status: Option<RepoStatus>,
    pub loading: bool,
    pub error: Option<String>,
    pub view: GitView,                 // Changes | History (P1)
    pub selected: Option<usize>,
    pub commit_input: Option<Entity<TextInput>>,
    pub generation: u64,               // 每次新请求自增
    pub cancel: Arc<AtomicBool>,       // 旧请求取消
    pub _task: Option<Task<()>>,       // 轮询任务，Drop 即取消
    pub client: Arc<dyn GitClient>,
}
```

- **执行**：每个操作 `std::thread::spawn`，运行完 `tx.send(GitMsg::{Status, Diff, Log, ActionResult})`。
- **回填**：`cx.spawn` 每 50ms `rx.try_recv()` 一次，`this.update(cx, …)`；实体已亡则退出
  （复用 `global_search.rs` 的模式）。
- **代次 / 取消**：新请求 `generation += 1` 并置位旧 `cancel`；消息携带 generation，
  只有与当前值一致才应用，避免旧结果覆盖新结果。
- **刷新触发**：打开面板、手动刷新、每次变更操作成功后、编辑保存（`EditorEvent::Save`）、
  切换工作区、面板重新获得焦点、watcher 侦测到 `.git/index` / `HEAD` 变化（防抖 400ms）。
- **写操作前**：若存在 dirty 标签，面板显示「编辑器有未保存修改，Git 将使用磁盘内容」
  提示与「保存全部并刷新」按钮——**不自动保存**。

### 3.5 UI 不落盘

面板只发请求、只读结果；所有磁盘 / 进程操作在 `git_client.rs` 与后台线程。Git 自己写
`.git` 不算应用落盘。面板展开状态、diff 文本不进入会话 / 恢复快照，只持久化
`open` 与 `width`。

### 3.6 集成点（精确落点）

| 项 | 位置 | 改动 |
|---|---|---|
| Root 字段 | `nn-app/src/main.rs` 的 `Root` | `git_panel: git_panel::GitPanelState`、`git_panel_focus: FocusHandle` |
| 布局 | `main.rs` `Root::render` 的主横向行 | 在 `children(sidebar)` 与编辑区容器后追加 `.children(git_panel::render)`；面板自身含 5px 左侧分隔条 |
| 动作 | `actions!`（main.rs:52-111） | `ToggleGitPanel`、`GitRefresh`、`GitStage`、`GitUnstage`、`GitDiscard`、`GitCommit`、`GitSelectUp/Down`、`GitEscape` |
| 键位 | `app_keybindings()` | `secondary-shift-g` → `ToggleGitPanel`；面板上下文键位独立函数并 `cx.bind_keys` 注册 |
| 焦点上下文 | 面板根 div | `.key_context("GitPanel").track_focus(&git_panel_focus)` |
| 菜单 | `menu_bar.rs` `MenuCommand` / `VIEW_MENU` / `Check` | 加 `ToggleGitPanel` 与可勾选项「Git 面板」 |
| 会话 | `storage.rs` `SessionState` | `git_panel_open: bool`（`#[serde(default)]`）、`git_panel_width: Option<f32>` |
| 保存点 | `Root::save_session` | 写入上述字段；启动读取点同步恢复 |
| 保存事件 | `EditorEvent::Save` 处理处 | 面板打开时触发一次防抖刷新 |
| 日志 | `logging::info/warn` | 打开仓库、刷新失败（stderr 首行）、提交失败 |
| i18n | `i18n.rs` | 新文案全部走 `t()` |
| 自测钩子 | `main.rs` 启动参数 | `NN_GIT_PANEL=1` 打开面板（截图 / 探针） |

`Ctrl+Shift+G` 当前未被占用（已核查 `secondary-shift-f` / `-t` / `tab` 等）。

---

## 4. 安全与边界

1. **破坏性操作必须确认**：丢弃工作区改动、删除未跟踪文件、切换分支（有未提交改动时）。
   确认弹窗显示完整路径与后果，默认焦点在「取消」。
2. **不做隐式操作**：不自动 `git add`、不自动提交、不自动 stash/rebase；用户点哪里做哪里。
3. **冲突 / 多步操作态**：检测 `u` 记录与 `# branch` 头；处于 merge/rebase/cherry-pick
   时显示横幅，提交按钮禁用并提示先解决冲突。
4. **detached HEAD**：显示警告；提交可执行但提示不会推进分支，建议新建分支。
5. **未安装 git**：启动时/首次打开面板探测 `git --version`；失败时面板显示「未检测到 git」
   与安装提示，不 disable 应用其余功能。
6. **大仓库**：`status` 条目超过 5000 截断并提示；diff 超过 5000 行截断；历史默认 50 条。
7. **自测安全**：`NN_SELFTEST` 下所有写操作禁用；探针指向临时 `git init` 仓库，绝不触碰
   用户仓库。selftest 缓存目录机制不覆盖 git，需显式使用临时仓库。
8. **路径安全**：所有路径以 `--` 结尾分隔符传给 git；不拼接 shell 字符串；日志中打印路径。
9. **未保存缓冲区**：见 §3.4，只提示不自动保存；提交的是磁盘内容。

---

## 5. 差异查看（P1）

- 数据：`git diff --unified=3 -- <path>` 的原文，`nn-git::diff` 解析为
  `{ header, hunks: [{ old_start, new_start, lines: [(tag, text)] }] }`。
- 渲染（v1）：面板内可展开的只读行列表（等宽字体），`+` 绿底 / `−` 红底 / 上下文默认色，
  行号双列；超过 5000 行截断。复用 `nn_tools::diff_tools` 的配色先例与
  global_search 的滑窗渲染思路，不直接复用 `CodeEditor`（其无只读模式，改造成本大）。
- 后续（P1+）：点击 diff 行 → `editor.restore_cursor` / `set_scroll_line` 跳到工作区文件；
  或提供「在编辑器中打开只读 diff 标签」（需要给 CodeEditor 增加 `read_only`，单独评估）。

---

## 6. 刷新与性能

- 不在后台轮询；面板收起时绝不刷新。
- 触发合并 + 400ms 防抖：打开 / 保存 / Git 操作后 / 工作区切换 / watcher 事件。
- `.git` 目录单独挂非递归 watcher（`index`、`HEAD`、`refs`），变化后防抖刷新；
  worktree 变化复用现有文件监视。
- 单次 `git status` 在常规仓库为毫秒级；线程执行，不阻塞渲染。
- 面板列表与 diff 均做条数上限，避免超大仓库拖慢绘制。

---

## 7. 测试计划

1. **`nn-git` 单测（无 IO）**：porcelain v2 各状态 fixture（普通修改 / 双向状态 /
   rename+copy / 未跟踪 / 冲突 / detached / no-upstream / 新仓库）；diff 头与 hunk 解析；
   log 记录分隔；命令构造（参数顺序与 `--`）。
2. **`CliGitClient` 集成测试**：临时目录 `git init` + 写文件 + `git add`，断言 status；
   `git` 不可用时跳过（CI 自带 git）。
3. **状态机单测**：代次丢弃旧结果、取消、错误映射为纯函数（headless）。
4. **`#[gpui::test]`**：`FakeGitClient` 驱动——面板开关 / 渲染行 / 暂存后列表变化 /
   提交校验 / 丢弃确认。
5. **NN_SELFTEST 探针**：临时仓库打开面板，断言状态行、刷新、写操作被禁用。
6. 门禁：`cargo fmt --check`、`cargo clippy -D warnings`、`cargo test --workspace`。

---

## 8. 里程碑

| 阶段 | 内容 | 交付 / 验收 |
|---|---|---|
| **G1 数据层** ✅ | 新建 `nn-git`：模型 + porcelain/diff/log 解析 + 命令构造；fixture 单测（17 个） | `cargo test -p nn-git` 全绿（2026-12-08 完成） |
| **G2 面板骨架** ✅ | 右 dock 布局、开关 / 调宽 / 会话持久化、后台刷新链路、状态列表与四种空态（2026-12-08 完成，`NN_GIT_PANEL=1` 启动钩子） | `FakeGitClient` 单测 + 真实临时仓库端到端测试 |
| **G3 写操作** ✅ | 暂存 / 取消暂存 / 丢弃（确认弹窗）/ 提交（多行框，禁用校验）/ 错误与成功 footer / 未保存警示（2026-12-08 完成） | `FakeGitClient` 状态机单测 + 真实临时仓库端到端 |
| **G4 查看增强** ✅ | 单文件只读 diff、最近提交历史与提交 diff、分支切换 / 新建、+N/−M 徽章；面板调整为左侧栏 Git 分区（2026-12-08 完成） | 解析单测 + 真实临时仓库端到端；UI 需目测 |
| **G5 收尾** | i18n、文档、README、性能上限、selftest 安全栅栏 | 全门禁绿，文档回填 |

预估：G1 ≈ 0.5–1 天，G2 ≈ 1–1.5 天，G3 ≈ 1–1.5 天，G4 ≈ 1–2 天。

---

## 9. 风险与对策

| 风险 | 对策 |
|---|---|
| porcelain 解析被特殊路径 / 转义破坏 | `-z` + `core.quotepath=false` + fixture 覆盖 rename/空格/中文路径 |
| 每命令一个进程的开销 | 仅面板需要时执行 + 防抖 + 不轮询；status 输出小 |
| 大仓库 status/diff 慢 | 后台线程 + 条数上限 + 截断提示 |
| git 版本差异（restore/switch） | 运行前探测能力，回退 reset/checkout |
| 破坏用户工作区 | 所有写操作显式确认、不用 force、不自动 add/commit |
| 未保存内容与提交不一致 | 明确提示「Git 使用磁盘内容」，提供「保存全部并刷新」 |
| 右 dock 挤压编辑区 | 默认宽 300、上限 560、可随时收起；分屏时仍可用 |
| selftest 误改用户仓库 | 写操作禁用 + 临时仓库 fixture |

---

## 10. 待拍板

| 决策 | 推荐 | 备选 |
|---|---|---|
| Git 后端 | **系统 git CLI + porcelain=v2 -z** | git2（打包/原生依赖风险）、gix（依赖树/API 演进） |
| 解析器位置 | **新 crate `nn-git`** | `nn-tools/src/git_tools.rs`（少一个 crate） |
| v1 范围 | **状态 + 暂存 + 提交 + 打开文件**（P0） | 直接含 diff/历史/分支 |
| diff 展示 | **面板内只读统一 diff（P1）** | 编辑区新增只读 diff 标签 |
| 面板开关键 | **`Ctrl+Shift+G`** | 状态栏按钮 / 仅菜单 |
| 网络操作（fetch/pull/push） | **v1 不做** | 后续里程碑 |