//! 工具箱面板：nn-tools 纯函数的可视化入口。
//!
//! 输入优先取编辑器选中文本（无选区时取全文），也支持在面板内编辑；
//! 结果展示在输出区，一键复制或替换编辑器选区。
//! 键位 `Ctrl+Shift+T` 打开 / 关闭。

use gpui::{
    ClipboardItem, CursorStyle, Entity, Focusable, MouseButton, MouseDownEvent, ScrollHandle,
    Subscription, Task, prelude::*, px, rgb, rgba,
};
use nn_core::{EncodingId, LineEnding, TextDocument, detect_language};
use nn_tools as tools;
use nn_ui::text_input::{TextInput, TextInputChanged};
use nn_ui::{CodeEditor, DocumentMeta, EditorEvent, EditorPrefs};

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
    Color,
    Jwt,
    Cron,
    Yaml,
}

impl ToolKind {
    const ALL: [ToolKind; 11] = [
        Self::Json,
        Self::Regex,
        Self::Timestamp,
        Self::Codec,
        Self::Hash,
        Self::Uuid,
        Self::Diff,
        Self::Color,
        Self::Jwt,
        Self::Cron,
        Self::Yaml,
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
            Self::Color => "颜色",
            Self::Jwt => "JWT",
            Self::Cron => "Cron",
            Self::Yaml => "YAML",
        }
    }
}

pub(super) struct ToolboxState {
    kind: ToolKind,
    /// 主输入：多行编辑器（JSON / YAML / diff 旧文本等）。
    pub(super) input: Entity<CodeEditor>,
    /// 第二多行输入（仅 Diff 的「新文本」使用；其他工具不渲染）。
    pub(super) input2: Entity<CodeEditor>,
    /// 短参数输入（子命令 / 正则模式 / 算法 / 数量）。
    pub(super) param: Entity<TextInput>,
    /// 输出（结果文本或错误信息）。
    pub(super) output: String,
    is_error: bool,
    output_scroll: ScrollHandle,
    _subscriptions: Vec<Subscription>,
    /// 后台任务（大文件哈希等），Drop 即取消。
    _task: Option<Task<()>>,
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
    let mut prefs = root.prefs.clone();
    prefs.font_size = 12.0;
    prefs.line_height = 18.0;
    prefs.word_wrap = false;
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
    let input = make_editor(&theme, &prefs, &selection, "input.json", cx);
    let input2 = make_editor(&theme, &prefs, "", "input.txt", cx);
    let param = {
        cx.new(|cx| {
            let mut field = TextInput::new("参数 / 子命令", cx);
            field.set_theme(theme, cx);
            field
        })
    };
    let subscriptions = vec![
        cx.subscribe(&input, |root: &mut Root, _, event: &EditorEvent, cx| {
            if matches!(event, EditorEvent::Changed) {
                clear_output(root, cx);
            }
        }),
        cx.subscribe(&input2, |root: &mut Root, _, event: &EditorEvent, cx| {
            if matches!(event, EditorEvent::Changed) {
                clear_output(root, cx);
            }
        }),
        cx.subscribe(&param, |root: &mut Root, _, _: &TextInputChanged, cx| {
            clear_output(root, cx);
        }),
    ];
    root.open_menu = None;
    root.toolbox = Some(ToolboxState {
        kind: ToolKind::Json,
        input: input.clone(),
        input2,
        param,
        output: String::new(),
        is_error: false,
        output_scroll: ScrollHandle::new(),
        _subscriptions: subscriptions,
        _task: None,
    });
    let focus = input.read(cx).focus_handle(cx);
    window.focus(&focus);
    cx.notify();
}

fn make_editor(
    theme: &nn_ui::Theme,
    prefs: &EditorPrefs,
    text: &str,
    path: &str,
    cx: &mut gpui::Context<Root>,
) -> Entity<CodeEditor> {
    let doc = TextDocument::new(text);
    let meta = DocumentMeta {
        path: None,
        encoding: EncodingId::Utf8,
        eol: LineEnding::Lf,
        language: detect_language(path, ""),
    };
    let theme = *theme;
    let prefs = prefs.clone();
    cx.new(move |cx| {
        let mut editor = CodeEditor::new(doc, meta, theme, cx);
        editor.set_compact(true, cx);
        editor.set_show_line_numbers(false, cx);
        editor.set_prefs(prefs, cx);
        editor
    })
}

fn clear_output(root: &mut Root, cx: &mut gpui::Context<Root>) {
    if let Some(state) = root.toolbox.as_mut() {
        state.output.clear();
        state.is_error = false;
        cx.notify();
    }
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
        // 主输入按工具切换语法高亮（JSON / YAML / 纯文本）
        let path = match kind {
            ToolKind::Json => "input.json",
            ToolKind::Yaml => "input.yaml",
            _ => "input.txt",
        };
        let input = state.input.clone();
        input.update(cx, |editor, cx| {
            editor.set_path(std::path::PathBuf::from(path), cx)
        });
        cx.notify();
    }

    /// 直接设置两个输入框（自测 / 程序化调用）。
    pub(super) fn toolbox_set_inputs(
        &mut self,
        main: &str,
        second: &str,
        cx: &mut gpui::Context<Self>,
    ) {
        let Some(state) = self.toolbox.as_ref() else {
            return;
        };
        let input = state.input.clone();
        let input2 = state.input2.clone();
        let param = state.param.clone();
        let main = main.to_string();
        let second = second.to_string();
        let second_for_param = second.clone();
        input.update(cx, move |editor, cx| editor.replace_all_text(&main, cx));
        input2.update(cx, move |editor, cx| editor.replace_all_text(&second, cx));
        param.update(cx, move |input, cx| input.set_content(second_for_param, cx));
        if let Some(state) = self.toolbox.as_mut() {
            state.output.clear();
            state.is_error = false;
        }
        cx.notify();
    }

    /// 从当前活动编辑器重新取输入（选区优先，否则全文）。
    pub(super) fn toolbox_load_from_editor(&mut self, cx: &mut gpui::Context<Self>) {
        let selection = self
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
        let Some(state) = self.toolbox.as_ref() else {
            return;
        };
        let input = state.input.clone();
        input.update(cx, move |editor, cx| {
            editor.replace_all_text(&selection, cx)
        });
        if let Some(state) = self.toolbox.as_mut() {
            state.output.clear();
            state.is_error = false;
        }
        cx.notify();
    }

    /// 清空主输入 / 第二输入 / 参数与结果。
    pub(super) fn toolbox_clear_inputs(&mut self, cx: &mut gpui::Context<Self>) {
        let Some(state) = self.toolbox.as_ref() else {
            return;
        };
        let input = state.input.clone();
        let input2 = state.input2.clone();
        let param = state.param.clone();
        input.update(cx, |editor, cx| editor.replace_all_text("", cx));
        input2.update(cx, |editor, cx| editor.replace_all_text("", cx));
        param.update(cx, |input, cx| input.set_content("", cx));
        if let Some(state) = self.toolbox.as_mut() {
            state.output.clear();
            state.is_error = false;
        }
        cx.notify();
    }

    pub(super) fn toolbox_run(&mut self, cx: &mut gpui::Context<Self>) {
        let Some(state) = self.toolbox.as_ref() else {
            return;
        };
        let kind = state.kind;
        let main = state.input.read(cx).text();
        let second = if kind == ToolKind::Diff {
            state.input2.read(cx).text()
        } else {
            state.param.read(cx).content()
        };

        // 文件哈希：后台线程流式计算，避免大文件卡住 UI
        if kind == ToolKind::Hash && second.trim() == "file" {
            let path = main.trim().to_string();
            if let Some(state) = self.toolbox.as_mut() {
                state.output = "计算中…".to_string();
                state.is_error = false;
            }
            let task = cx.spawn(async move |this, cx| {
                let result = cx
                    .background_executor()
                    .spawn(async move { nn_tools::hash_file_all(std::path::Path::new(&path)) })
                    .await;
                this.update(cx, |root, cx| {
                    if let Some(state) = root.toolbox.as_mut() {
                        match result {
                            Ok(hashes) => {
                                state.output = hashes
                                    .into_iter()
                                    .map(|(kind, digest)| format!("{}\t{digest}", kind.id()))
                                    .collect::<Vec<_>>()
                                    .join("\n");
                                state.is_error = false;
                            }
                            Err(err) => {
                                state.output = err;
                                state.is_error = true;
                            }
                        }
                        state._task = None;
                    }
                    cx.notify();
                })
                .ok();
            });
            if let Some(state) = self.toolbox.as_mut() {
                state._task = Some(task);
            }
            cx.notify();
            return;
        }

        let (output, is_error) = run_tool(kind, main, second);
        if let Some(state) = self.toolbox.as_mut() {
            state.output = output;
            state.is_error = is_error;
        }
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
        ToolKind::Color => match tools::convert_color(main) {
            Ok(report) => (
                format!(
                    "HEX  {}\nRGB  {}\nHSL  {}\nRGBA ({}, {}, {}, {:.2})",
                    report.hex,
                    report.rgb,
                    report.hsl,
                    report.rgba.r,
                    report.rgba.g,
                    report.rgba.b,
                    report.rgba.a
                ),
                false,
            ),
            Err(err) => (err, true),
        },
        ToolKind::Jwt => match tools::decode_jwt(main) {
            Ok(info) => {
                let mut out = String::new();
                out.push_str("Header:\n");
                out.push_str(&info.header_json);
                out.push_str("\n\nPayload:\n");
                out.push_str(&info.payload_json);
                if !info.time_notes.is_empty() {
                    out.push_str("\n\n时间声明:\n");
                    out.push_str(&info.time_notes.join("\n"));
                }
                out.push_str(&format!("\n\n签名段 {} 字节（未验证）", info.signature_len));
                (out, false)
            }
            Err(err) => (err, true),
        },
        ToolKind::Cron => {
            if main.trim().is_empty() {
                return ("请输入 cron 表达式".to_string(), true);
            }
            let count = second.trim().parse::<usize>().unwrap_or(5);
            let result = tools::next_runs(main, count);
            unwrap_result(result.map(|runs| {
                let mut out = format!("接下来 {} 次运行（UTC）：\n", runs.len());
                for run in runs {
                    out.push_str(&format!("  {run}\n"));
                }
                out
            }))
        }
        ToolKind::Yaml => {
            let result = match second.trim() {
                "validate" | "" => match tools::validate_yaml(main) {
                    Ok(()) => Ok("✓ YAML 格式正确".to_string()),
                    Err((msg, line, col)) => Err(match (line, col) {
                        (Some(line), Some(col)) => format!("第 {line} 行第 {col} 列：{msg}"),
                        _ => msg,
                    }),
                },
                "format" => tools::format_yaml(main),
                "json" => tools::yaml_to_json(main),
                "fromjson" => tools::json_to_yaml(main),
                other => Err(format!(
                    "未知子命令 {other:?}（validate / format / json / fromjson）"
                )),
            };
            unwrap_result(result)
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
    let output_scroll = state.output_scroll.clone();
    let mono = root.prefs.font_family.clone();
    let input = state.input.clone();
    let input2 = state.input2.clone();
    let param = state.param.clone();

    let label = |text: &'static str| {
        gpui::div()
            .text_size(px(10.))
            .text_color(rgb(theme.muted))
            .child(text)
    };

    // 左侧工具标签
    let mut tabs = gpui::div()
        .flex()
        .flex_col()
        .w(px(92.))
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
                .hover(|style| style.bg(rgb(theme.body_bg)))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |root, _: &MouseDownEvent, _, cx| {
                        root.toolbox_select_kind(candidate, cx);
                    }),
                )
                .child(candidate.label()),
        );
    }

    let (second_hint, main_hint) = match kind {
        ToolKind::Json => ("子命令：pretty / compact / validate / toml", "JSON 文本"),
        ToolKind::Regex => ("正则模式", "被测文本"),
        ToolKind::Timestamp => ("留空（自动判断方向）", "Unix 时间戳或 ISO8601"),
        ToolKind::Codec => ("子命令：b64e / b64d / urle / urld", "输入文本"),
        ToolKind::Hash => (
            "算法：md5 / sha1 / sha256 / crc32 / all；填 file 对主输入路径计算",
            "被哈希文本或文件路径",
        ),
        ToolKind::Uuid => ("数量（默认 1）", "版本：v4（默认）/ v7"),
        ToolKind::Diff => ("", "旧文本"),
        ToolKind::Color => (
            "留空（输出 HEX / RGB / HSL）",
            "颜色：#336699 / rgb(...) / hsl(...)",
        ),
        ToolKind::Jwt => ("留空（解码 header / payload）", "JWT 令牌"),
        ToolKind::Cron => ("次数（默认 5）", "cron 表达式（5 或 6 段）"),
        ToolKind::Yaml => (
            "子命令：validate / format / json / fromjson",
            "YAML 或 JSON 文本",
        ),
    };

    let editor_box = |entity: Entity<CodeEditor>| {
        gpui::div()
            .flex_1()
            .min_h(px(0.))
            .rounded(px(4.))
            .border_1()
            .border_color(rgb(theme.overlay))
            .overflow_hidden()
            .child(entity)
    };

    // 编辑区：Diff 并排显示旧 / 新文本，其余工具单块多行输入
    let editor_area = if kind == ToolKind::Diff {
        gpui::div()
            .flex()
            .gap_2()
            .h(px(220.))
            .flex_shrink_0()
            .child(
                gpui::div()
                    .flex_1()
                    .min_w(px(0.))
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(label("旧文本"))
                    .child(editor_box(input.clone())),
            )
            .child(
                gpui::div()
                    .flex_1()
                    .min_w(px(0.))
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(label("新文本"))
                    .child(editor_box(input2.clone())),
            )
    } else {
        gpui::div()
            .flex()
            .flex_col()
            .gap_1()
            .h(px(220.))
            .flex_shrink_0()
            .child(label(main_hint))
            .child(editor_box(input.clone()))
    };

    let param_area = (kind != ToolKind::Diff).then(|| {
        gpui::div()
            .flex()
            .flex_col()
            .gap_1()
            .flex_shrink_0()
            .child(label(second_hint))
            .child(param.clone())
    });

    let buttons = gpui::div()
        .flex()
        .items_center()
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
                .hover(|style| style.opacity(0.9))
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
        )
        .child(
            gpui::div()
                .id("toolbox-copy")
                .px_3()
                .py_1()
                .rounded(px(4.))
                .border_1()
                .border_color(rgb(theme.overlay))
                .text_size(px(12.))
                .text_color(rgb(if output.is_empty() {
                    theme.muted
                } else {
                    theme.fg
                }))
                .cursor(CursorStyle::PointingHand)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|root, _: &MouseDownEvent, _, cx| {
                        if let Some(state) = root.toolbox.as_ref()
                            && !state.output.is_empty()
                        {
                            cx.write_to_clipboard(ClipboardItem::new_string(state.output.clone()));
                        }
                    }),
                )
                .child("复制结果"),
        )
        .child(
            gpui::div()
                .id("toolbox-load")
                .px_3()
                .py_1()
                .rounded(px(4.))
                .border_1()
                .border_color(rgb(theme.overlay))
                .text_size(px(12.))
                .text_color(rgb(theme.fg))
                .cursor(CursorStyle::PointingHand)
                .hover(|style| style.bg(rgb(theme.body_bg)))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|root, _: &MouseDownEvent, _, cx| {
                        root.toolbox_load_from_editor(cx);
                    }),
                )
                .child("取编辑器"),
        )
        .child(
            gpui::div()
                .id("toolbox-clear")
                .px_3()
                .py_1()
                .rounded(px(4.))
                .border_1()
                .border_color(rgb(theme.overlay))
                .text_size(px(12.))
                .text_color(rgb(theme.muted))
                .cursor(CursorStyle::PointingHand)
                .hover(|style| style.bg(rgb(theme.body_bg)))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|root, _: &MouseDownEvent, _, cx| {
                        root.toolbox_clear_inputs(cx);
                    }),
                )
                .child("清空"),
        )
        .child(gpui::div().flex_1())
        .child(
            gpui::div()
                .text_size(px(10.))
                .text_color(rgb(theme.muted))
                .child("Ctrl+Enter 运行 · Ctrl+Shift+T 关闭"),
        );

    let output_lines = output.lines().count();
    let output_header = gpui::div()
        .flex()
        .items_center()
        .gap_2()
        .child(label("结果"))
        .child(
            gpui::div()
                .text_size(px(10.))
                .text_color(rgb(theme.muted))
                .child(format!("{output_lines} 行")),
        )
        .child(gpui::div().flex_1())
        .child(
            gpui::div()
                .text_size(px(10.))
                .text_color(rgb(theme.muted))
                .child(match kind {
                    ToolKind::Diff => "行级差异",
                    _ => "纯文本结果",
                }),
        );

    let output_empty = output.is_empty();
    let output_body = gpui::div()
        .id("toolbox-output")
        .flex_1()
        .min_h(px(80.))
        .overflow_y_scroll()
        .track_scroll(&output_scroll)
        .p_2()
        .rounded(px(4.))
        .bg(rgb(if is_error {
            theme.surface
        } else {
            theme.code_bg
        }))
        .border_1()
        .border_color(rgb(if is_error { theme.red } else { theme.overlay }))
        .text_size(px(12.))
        .font_family(mono)
        .text_color(rgb(if is_error { theme.red } else { theme.fg }))
        .child(if output_empty {
            gpui::div()
                .text_color(rgb(theme.muted))
                .child("运行后结果显示在这里")
        } else {
            gpui::div().child(output.clone())
        });

    let header = gpui::div()
        .flex()
        .items_center()
        .gap_2()
        .h(px(34.))
        .px_1()
        .border_b_1()
        .border_color(rgb(theme.overlay))
        .child(
            gpui::div()
                .text_size(px(14.))
                .text_color(rgb(theme.fg))
                .child("工具箱"),
        )
        .child(
            gpui::div()
                .text_size(px(11.))
                .text_color(rgb(theme.muted))
                .child(kind.label()),
        )
        .child(gpui::div().flex_1())
        .child(
            gpui::div()
                .id("toolbox-close")
                .px_2()
                .rounded(px(3.))
                .text_size(px(16.))
                .text_color(rgb(theme.muted))
                .cursor(CursorStyle::PointingHand)
                .hover(|style| style.bg(rgb(theme.body_bg)).text_color(rgb(theme.fg)))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|root, _: &MouseDownEvent, window, cx| {
                        close(root, window, cx);
                    }),
                )
                .child("×"),
        );

    let body = gpui::div()
        .flex_1()
        .min_w(px(0.))
        .min_h(px(0.))
        .flex()
        .flex_col()
        .gap_2()
        .child(editor_area)
        .children(param_area)
        .child(buttons)
        .child(output_header)
        .child(output_body);

    let card = gpui::div()
        .id("toolbox")
        .w(px(820.))
        .h(px(640.))
        .p_3()
        .rounded(px(8.))
        .bg(rgb(theme.surface))
        .border_1()
        .border_color(rgb(theme.overlay))
        .shadow_lg()
        .flex()
        .flex_col()
        .gap_2()
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|_, _: &MouseDownEvent, _, cx| cx.stop_propagation()),
        )
        .child(header)
        .child(
            gpui::div()
                .flex()
                .flex_1()
                .min_h(px(0.))
                .gap_3()
                .child(tabs)
                .child(body),
        );

    Some(
        gpui::div()
            .absolute()
            .top(px(0.))
            .left(px(0.))
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(rgba(theme.modal_backdrop))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|root, _: &MouseDownEvent, window, cx| close(root, window, cx)),
            )
            .child(card)
            .into_any_element(),
    )
}
