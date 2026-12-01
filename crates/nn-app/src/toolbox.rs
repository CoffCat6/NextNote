//! 工具箱面板：nn-tools 纯函数的可视化入口。
//!
//! 输入优先取编辑器选中文本（无选区时取全文），也支持在面板内编辑；
//! 结果展示在输出区，一键复制或替换编辑器选区。
//! 键位 `Ctrl+Shift+T` 打开 / 关闭。

use gpui::{
    CursorStyle, Entity, Focusable, MouseButton, MouseDownEvent, Subscription, prelude::*, px, rgb,
    rgba,
};
use nn_tools as tools;
use nn_ui::text_input::{TextInput, TextInputChanged};

use crate::Root;

/// 工具类别（面板左侧的标签）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ToolKind {
    Json,
    Regex,
    Timestamp,
    Codec,
    Hash,
    Uuid,
    Diff,
}

impl ToolKind {
    const ALL: [ToolKind; 7] = [
        Self::Json,
        Self::Regex,
        Self::Timestamp,
        Self::Codec,
        Self::Hash,
        Self::Uuid,
        Self::Diff,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::Json => "JSON",
            Self::Regex => "正则",
            Self::Timestamp => "时间戳",
            Self::Codec => "编解码",
            Self::Hash => "哈希",
            Self::Uuid => "UUID",
            Self::Diff => "Diff",
        }
    }
}

pub(super) struct ToolboxState {
    kind: ToolKind,
    /// 输入框（各工具共用：主输入或正则模式 / diff 旧文本）。
    input: Entity<TextInput>,
    /// 第二输入（正则的模式 / diff 的新文本）。
    pub(super) input2: Entity<TextInput>,
    /// 输出（结果文本或错误信息）。
    pub(super) output: String,
    is_error: bool,
    _subscriptions: Vec<Subscription>,
}

pub(super) fn open(root: &mut Root, window: &mut gpui::Window, cx: &mut gpui::Context<Root>) {
    if root.toolbox.is_some() {
        close(root, window, cx);
        return;
    }
    if root.modal_open() {
        return;
    }
    let theme = root.theme;
    let selection = root
        .active_editor()
        .map(|editor| {
            let e = editor.read(cx);
            if e.has_selection() {
                e.selection_text()
            } else {
                e.text()
            }
        })
        .unwrap_or_default();
    let (input, input2, subscriptions) = make_inputs(theme, selection, String::new(), cx);
    root.open_menu = None;
    root.toolbox = Some(ToolboxState {
        kind: ToolKind::Json,
        input,
        input2,
        output: String::new(),
        is_error: false,
        _subscriptions: subscriptions,
    });
    let focus = root
        .toolbox
        .as_ref()
        .unwrap()
        .input
        .read(cx)
        .focus_handle(cx);
    window.focus(&focus);
    cx.notify();
}

fn make_inputs(
    theme: nn_ui::Theme,
    main: String,
    second: String,
    cx: &mut gpui::Context<Root>,
) -> (Entity<TextInput>, Entity<TextInput>, Vec<Subscription>) {
    let main2 = main.clone();
    let input = cx.new(move |cx| {
        let mut field = TextInput::new("输入…", cx);
        field.set_theme(theme, cx);
        if !main2.is_empty() {
            field.set_content(main2, cx);
        }
        field
    });
    let second2 = second.clone();
    let input2 = cx.new(move |cx| {
        let mut field = TextInput::new("第二输入…", cx);
        field.set_theme(theme, cx);
        if !second2.is_empty() {
            field.set_content(second2, cx);
        }
        field
    });
    // 输入变化即清空旧结果（结果由「运行」或即时工具产出）
    let subscriptions =
        vec![
            cx.subscribe(&input, |root: &mut Root, _, _: &TextInputChanged, cx| {
                if let Some(state) = root.toolbox.as_mut() {
                    state.output.clear();
                    state.is_error = false;
                    cx.notify();
                }
            }),
        ];
    (input, input2, subscriptions)
}

pub(super) fn close(root: &mut Root, window: &mut gpui::Window, cx: &mut gpui::Context<Root>) {
    if root.toolbox.take().is_none() {
        return;
    }
    root.focus_active(window, cx);
    cx.notify();
}

impl Root {
    pub(super) fn toolbox_select_kind(&mut self, kind: ToolKind, cx: &mut gpui::Context<Self>) {
        let Some(state) = self.toolbox.as_mut() else {
            return;
        };
        state.kind = kind;
        state.output.clear();
        state.is_error = false;
        cx.notify();
    }

    pub(super) fn toolbox_run(&mut self, cx: &mut gpui::Context<Self>) {
        let Some(state) = self.toolbox.as_mut() else {
            return;
        };
        let main = state.input.read(cx).content();
        let second = state.input2.read(cx).content();
        let (output, is_error) = run_tool(state.kind, main, second);
        state.output = output;
        state.is_error = is_error;
        cx.notify();
    }
}

fn run_tool(kind: ToolKind, main: String, second: String) -> (String, bool) {
    let (main, second) = (main.as_str(), second.as_str());
    match kind {
        ToolKind::Json => {
            let result = match second.trim() {
                "pretty" | "" => tools::format_pretty(main),
                "compact" => tools::compact(main),
                "validate" => match tools::validate(main) {
                    Ok(()) => Ok("✓ JSON 格式正确".to_string()),
                    Err((msg, line, col)) => Err(format!("第 {line} 行第 {col} 列：{msg}")),
                },
                "toml" => tools::json_to_toml(main),
                other => Err(format!(
                    "未知子命令 {other:?}（pretty / compact / validate / toml）"
                )),
            };
            unwrap_result(result)
        }
        ToolKind::Regex => {
            let report = tools::test_regex(main, second);
            match report.error {
                Some(err) => (err, true),
                None if report.matches.is_empty() => ("没有匹配".to_string(), false),
                None => {
                    let mut out = format!("{} 处匹配：\n", report.matches.len());
                    for m in report.matches.iter().take(100) {
                        out.push_str(&format!(
                            "  第 {} 行第 {} 列: {:?}",
                            m.line + 1,
                            m.column + 1,
                            m.text
                        ));
                        if m.groups.len() > 1 {
                            let groups: Vec<String> = m
                                .groups
                                .iter()
                                .enumerate()
                                .skip(1)
                                .map(|(i, g)| match g {
                                    Some(text) => format!("{}={:?}", i, text),
                                    None => format!("{i}=∅"),
                                })
                                .collect();
                            out.push_str(&format!("  [{}]", groups.join(", ")));
                        }
                        out.push('\n');
                    }
                    (out, false)
                }
            }
        }
        ToolKind::Timestamp => {
            let text = main.trim();
            let result = if text.contains(['T', ' ']) || text.contains('-') {
                // ISO → Unix
                if text.len() > 13 || text.contains('.') {
                    tools::iso_to_unix_millis(text).map(|ms| format!("{} ms\n{} s", ms, ms / 1000))
                } else {
                    tools::iso_to_unix(text).map(|s| format!("{} s\n{} ms", s, s * 1000))
                }
            } else {
                text.parse::<i64>()
                    .map_err(|_| "输入不是整数时间戳".to_string())
                    .map(|n| {
                        if text.len() > 11 {
                            tools::unix_millis_to_iso(n)
                        } else {
                            tools::unix_to_iso(n)
                        }
                    })
            };
            unwrap_result(result.map(|s| {
                format!(
                    "当前：{}\n{}",
                    tools::unix_millis_to_iso(tools::now_unix_millis()),
                    s
                )
            }))
        }
        ToolKind::Codec => {
            let result = match second.trim() {
                "b64e" | "" => Ok(tools::base64_encode(main)),
                "b64d" => tools::base64_decode(main),
                "urle" => Ok(tools::url_encode(main)),
                "urld" => tools::url_decode(main),
                other => Err(format!("未知子命令 {other:?}（b64e / b64d / urle / urld）")),
            };
            unwrap_result(result)
        }
        ToolKind::Hash => {
            let kind = tools::HashKind::from_id(second.trim()).unwrap_or(tools::HashKind::Sha256);
            let hashes: Vec<String> = if second.trim().is_empty() || second.trim() == "all" {
                tools::HashKind::ALL
                    .iter()
                    .map(|k| format!("{}\t{}", k.id(), tools::hash_text(*k, main)))
                    .collect()
            } else {
                vec![tools::hash_text(kind, main)]
            };
            (hashes.join("\n"), false)
        }
        ToolKind::Uuid => {
            let count = second.trim().parse::<usize>().unwrap_or(1);
            let version = if main.trim().eq_ignore_ascii_case("v7") {
                tools::UuidVersion::V7
            } else {
                tools::UuidVersion::V4
            };
            (tools::generate_batch(version, count).join("\n"), false)
        }
        ToolKind::Diff => {
            let diff = tools::diff_lines(main, second);
            let summary = tools::summarize(&diff);
            let mut out = format!(
                "+{} -{} 行变更（{} 行相同）\n",
                summary.inserted, summary.deleted, summary.equal
            );
            for line in diff.iter().take(500) {
                let sign = match line.tag {
                    tools::DiffTag::Equal => ' ',
                    tools::DiffTag::Insert => '+',
                    tools::DiffTag::Delete => '-',
                };
                out.push(sign);
                out.push_str(&format!("{:>4} | {}\n", line.line + 1, line.text));
            }
            (out, false)
        }
    }
}

fn unwrap_result(result: Result<String, String>) -> (String, bool) {
    match result {
        Ok(text) => (text, false),
        Err(err) => (err, true),
    }
}

/// 把输出写回编辑器选区（无选区则追加到文档末尾换行之后）。
pub(super) fn insert_output(
    root: &mut Root,
    window: &mut gpui::Window,
    cx: &mut gpui::Context<Root>,
) {
    let Some(state) = root.toolbox.as_ref() else {
        return;
    };
    if state.output.is_empty() || state.is_error {
        return;
    }
    let text = state.output.clone();
    let Some(editor) = root.active_editor() else {
        return;
    };
    editor.update(cx, |editor, cx| {
        editor.insert_text_at_selection(&text, cx);
    });
    root.focus_active(window, cx);
    cx.notify();
}

pub(super) fn render(root: &mut Root, cx: &mut gpui::Context<Root>) -> Option<gpui::AnyElement> {
    let state = root.toolbox.as_ref()?;
    let theme = root.theme;
    let kind = state.kind;
    let output = state.output.clone();
    let is_error = state.is_error;

    // 左侧标签栏
    let mut tabs = gpui::div()
        .flex()
        .flex_col()
        .w(px(84.))
        .flex_shrink_0()
        .gap(px(2.));
    for (index, candidate) in ToolKind::ALL.iter().enumerate() {
        let candidate = *candidate;
        let selected = candidate == kind;
        tabs = tabs.child(
            gpui::div()
                .id(("toolbox-tab", index))
                .px_2()
                .py_1()
                .rounded(px(3.))
                .text_size(px(12.))
                .text_color(rgb(if selected { theme.blue } else { theme.muted }))
                .bg(rgb(if selected {
                    theme.body_bg
                } else {
                    theme.surface
                }))
                .cursor(CursorStyle::PointingHand)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |root, _: &MouseDownEvent, _, cx| {
                        root.toolbox_select_kind(candidate, cx);
                    }),
                )
                .child(candidate.label()),
        );
    }

    // 第二输入的提示文案（随工具变化）
    let (second_hint, main_hint) = match kind {
        ToolKind::Json => ("子命令：pretty / compact / validate / toml", "JSON 文本"),
        ToolKind::Regex => ("正则模式", "被测文本"),
        ToolKind::Timestamp => ("留空（自动判断方向）", "Unix 时间戳或 ISO8601"),
        ToolKind::Codec => ("子命令：b64e / b64d / urle / urld", "输入文本"),
        ToolKind::Hash => ("算法：md5 / sha1 / sha256 / crc32 / all", "被哈希文本"),
        ToolKind::Uuid => ("数量（默认 1）", "版本：v4（默认）/ v7"),
        ToolKind::Diff => ("新文本", "旧文本"),
    };

    let output_row = gpui::div()
        .flex_1()
        .min_h(px(0.))
        .py_1()
        .when(!output.is_empty(), |row| {
            row.child(
                gpui::div()
                    .w_full()
                    .max_h(px(360.))
                    .overflow_hidden()
                    .p_2()
                    .rounded(px(4.))
                    .bg(rgb(if is_error {
                        theme.surface
                    } else {
                        theme.code_bg
                    }))
                    .border_1()
                    .border_color(rgb(if is_error { theme.red } else { theme.overlay }))
                    .text_size(px(11.))
                    .text_color(rgb(if is_error { theme.red } else { theme.fg }))
                    .child(output.clone()),
            )
        });

    let body = gpui::div()
        .flex_1()
        .min_w(px(0.))
        .flex()
        .flex_col()
        .gap_2()
        .child(
            gpui::div().flex().flex_col().gap_1().child(
                gpui::div()
                    .text_size(px(10.))
                    .text_color(rgb(theme.muted))
                    .child(main_hint),
            ),
        )
        .child(state.input.clone())
        .child(
            gpui::div().flex().flex_col().gap_1().child(
                gpui::div()
                    .text_size(px(10.))
                    .text_color(rgb(theme.muted))
                    .child(second_hint),
            ),
        )
        .child(state.input2.clone())
        .child(
            gpui::div()
                .flex()
                .gap_2()
                .child(
                    gpui::div()
                        .id("toolbox-run")
                        .px_3()
                        .py_1()
                        .rounded(px(4.))
                        .bg(rgb(theme.blue))
                        .text_size(px(12.))
                        .text_color(rgb(theme.bg))
                        .cursor(CursorStyle::PointingHand)
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|root, _: &MouseDownEvent, _, cx| {
                                root.toolbox_run(cx);
                            }),
                        )
                        .child("运行"),
                )
                .child(
                    gpui::div()
                        .id("toolbox-insert")
                        .px_3()
                        .py_1()
                        .rounded(px(4.))
                        .border_1()
                        .border_color(rgb(theme.overlay))
                        .text_size(px(12.))
                        .text_color(rgb(if output.is_empty() || is_error {
                            theme.muted
                        } else {
                            theme.fg
                        }))
                        .cursor(CursorStyle::PointingHand)
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|root, _: &MouseDownEvent, window, cx| {
                                insert_output(root, window, cx);
                            }),
                        )
                        .child("插入编辑器"),
                ),
        )
        .child(output_row);

    let card = gpui::div()
        .id("toolbox")
        .w(px(480.))
        .h(px(560.))
        .p_3()
        .rounded(px(8.))
        .bg(rgb(theme.surface))
        .border_1()
        .border_color(rgb(theme.overlay))
        .shadow_lg()
        .flex()
        .gap_3()
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|_, _: &MouseDownEvent, _, cx| cx.stop_propagation()),
        )
        .child(tabs)
        .child(body);

    Some(
        gpui::div()
            .absolute()
            .top(px(0.))
            .left(px(0.))
            .size_full()
            .flex()
            .items_start()
            .justify_center()
            .pt(px(80.))
            .bg(rgba(theme.modal_backdrop))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|root, _: &MouseDownEvent, window, cx| close(root, window, cx)),
            )
            .child(card)
            .into_any_element(),
    )
}
