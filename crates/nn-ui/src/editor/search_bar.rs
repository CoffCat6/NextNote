//! 查找 / 替换面板（渲染 + 输入框接线）。
//!
//! 输入框复用 `crate::text_input::TextInput`（nextmd 资产，完整 IME）。
//! 面板浮在编辑区右上角；`Find`（Ctrl+F）打开并聚焦查询框，Esc 关闭。

use gpui::{
    App, Context, Entity, Focusable, InteractiveElement, IntoElement, ParentElement, RenderOnce,
    StatefulInteractiveElement, Styled, Window, div, prelude::*, px, rgb,
};

use crate::text_input::{TextInput, TextInputChanged, TextInputSubmitted};
use crate::theme::Theme;

use super::CodeEditor;

/// 面板的两个输入框实体。
#[derive(Clone)]
pub(crate) struct SearchInputs {
    pub query: Entity<TextInput>,
    pub replacement: Entity<TextInput>,
}

impl CodeEditor {
    /// 查询框的焦点句柄（面板打开时聚焦）。
    pub(crate) fn search_query_focus(&self, cx: &App) -> gpui::FocusHandle {
        self.search_inputs
            .as_ref()
            .map(|i| i.query.read(cx).focus_handle(cx))
            .unwrap_or_else(|| self.focus_handle.clone())
    }

    /// 懒创建输入框并订阅其事件（查询变化 → 重算匹配；Enter → 下一个）。
    pub(crate) fn ensure_search_inputs(&mut self, cx: &mut Context<Self>) {
        if self.search_inputs.is_some() {
            return;
        }
        let theme = self.theme;
        let query = cx.new(|cx| {
            let mut input = TextInput::new_compact("查找", cx);
            input.set_theme(theme, cx);
            input
        });
        let replacement = cx.new(|cx| {
            let mut input = TextInput::new_compact("替换为（留空即删除）", cx);
            input.set_theme(theme, cx);
            input
        });
        cx.subscribe(&query, |this, _, event: &TextInputChanged, cx| {
            // 输入时防抖重算，避免逐键全量扫描大文件。
            this.schedule_search_recompute(event.0.clone(), cx);
        })
        .detach();
        cx.subscribe(&query, |this, _, _: &TextInputSubmitted, cx| {
            // Enter 前把挂起的防抖重算结算掉，保证跳到的是最新匹配。
            this.flush_search_recompute(cx);
            this.search_next(cx);
        })
        .detach();
        cx.subscribe(&replacement, |this, _, event: &TextInputChanged, cx| {
            this.set_search_replacement(&event.0, cx);
        })
        .detach();
        cx.subscribe(&replacement, |this, _, _: &TextInputSubmitted, cx| {
            this.replace_current(cx);
        })
        .detach();
        self.search_inputs = Some(SearchInputs { query, replacement });
    }

    /// 面板打开时把已有查询同步进输入框（避免重复触发重算）。
    pub(crate) fn sync_query_into_input(&mut self, cx: &mut Context<Self>) {
        let Some(inputs) = self.search_inputs.clone() else {
            return;
        };
        let query = self.search.query.clone();
        inputs.query.update(cx, |input, cx| {
            if input.content() != query {
                input.set_content(query, cx);
            }
        });
    }
}

/// 查找面板（RenderOnce，每帧由编辑器 render 构造）。
#[derive(IntoElement)]
pub(crate) struct SearchBar {
    pub inputs: SearchInputs,
    pub state: crate::editor::search::SearchState,
    pub theme: Theme,
    /// 编辑器实体（按钮动作派发目标）。
    pub editor: Entity<CodeEditor>,
}

/// 按钮点击回调。
type PillClick = Box<dyn Fn(&mut CodeEditor, &mut Window, &mut Context<CodeEditor>) + 'static>;

/// 面板里的一个小按钮。
struct Pill {
    id: &'static str,
    label: String,
    active: bool,
    on_click: PillClick,
}

impl RenderOnce for SearchBar {
    fn render(self, window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let theme = self.theme;
        let state = self.state;
        let editor = self.editor.clone();

        let pill = |Pill {
                        id,
                        label,
                        active,
                        on_click,
                    }: Pill| {
            let editor = editor.clone();
            div()
                .id(id)
                .px_2()
                .py_1()
                .rounded(px(4.))
                .text_size(px(11.))
                .cursor_pointer()
                .bg(rgb(if active { theme.blue } else { theme.surface }))
                .text_color(rgb(if active { theme.bg } else { theme.muted }))
                .on_click(window.listener_for(&editor, move |this, _, window, cx| {
                    on_click(this, window, cx)
                }))
                .child(label)
        };

        let count_label = if state.matches.is_empty() {
            "无结果".to_string()
        } else {
            format!("{}/{}", state.current + 1, state.matches.len())
        };

        div()
            .id("search-bar")
            // 与通用的 TextInput 上下文分开：Enter 只在查找栏里表示“下一个匹配”，
            // 快速打开等其它输入框可以各自绑定 Enter。
            .key_context("SearchBar")
            .absolute()
            .top(px(6.))
            .right(px(12.))
            .flex()
            .flex_col()
            .gap(px(6.))
            .p(px(8.))
            .rounded(px(8.))
            .bg(rgb(theme.surface))
            .border_1()
            .border_color(rgb(theme.overlay))
            .shadow_lg()
            // 查询行
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(div().w(px(240.)).child(self.inputs.query.clone()))
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(rgb(if state.invalid {
                                theme.red
                            } else {
                                theme.muted
                            }))
                            .child(if state.invalid {
                                "正则错误".to_string()
                            } else {
                                count_label
                            }),
                    )
                    .child(pill(Pill {
                        id: "find-prev",
                        label: "↑".into(),
                        active: false,
                        on_click: Box::new(|this, window, cx| {
                            this.search_prev(cx);
                            refocus_query(this, window, cx);
                        }),
                    }))
                    .child(pill(Pill {
                        id: "find-next",
                        label: "↓".into(),
                        active: false,
                        on_click: Box::new(|this, window, cx| {
                            this.search_next(cx);
                            refocus_query(this, window, cx);
                        }),
                    }))
                    .child(pill(Pill {
                        id: "find-case",
                        label: "Aa".into(),
                        active: state.case_sensitive,
                        on_click: Box::new(|this, window, cx| {
                            this.search.case_sensitive = !this.search.case_sensitive;
                            this.recompute_matches(cx);
                            refocus_query(this, window, cx);
                        }),
                    }))
                    .child(pill(Pill {
                        id: "find-regex",
                        label: ".*".into(),
                        active: state.use_regex,
                        on_click: Box::new(|this, window, cx| {
                            this.search.use_regex = !this.search.use_regex;
                            this.recompute_matches(cx);
                            refocus_query(this, window, cx);
                        }),
                    }))
                    .child(pill(Pill {
                        id: "find-word",
                        label: "词".into(),
                        active: state.whole_word,
                        on_click: Box::new(|this, window, cx| {
                            this.search.whole_word = !this.search.whole_word;
                            this.recompute_matches(cx);
                            refocus_query(this, window, cx);
                        }),
                    }))
                    .child(pill(Pill {
                        id: "find-selection",
                        label: "选区内".into(),
                        active: state.in_selection,
                        on_click: Box::new(|this, window, cx| {
                            this.toggle_search_in_selection(cx);
                            refocus_query(this, window, cx);
                        }),
                    }))
                    .child(pill(Pill {
                        id: "find-close",
                        label: "×".into(),
                        active: false,
                        on_click: Box::new(|this, _, cx| this.close_search(cx)),
                    })),
            )
            // 替换行
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(div().w(px(240.)).child(self.inputs.replacement.clone()))
                    .child(pill(Pill {
                        id: "replace-one",
                        label: "替换".into(),
                        active: false,
                        on_click: Box::new(|this, _, cx| {
                            this.replace_current(cx);
                        }),
                    }))
                    .child(pill(Pill {
                        id: "replace-all",
                        label: "全部替换".into(),
                        active: false,
                        on_click: Box::new(|this, _, cx| {
                            this.replace_all(cx);
                        }),
                    }))
                    .child(pill(Pill {
                        id: "replace-preserve-case",
                        label: "保留大小写".into(),
                        active: state.preserve_case,
                        on_click: Box::new(|this, window, cx| {
                            this.search.preserve_case = !this.search.preserve_case;
                            cx.notify();
                            // 点按钮后把焦点还给替换输入框，方便继续输入。
                            if let Some(inputs) = this.search_inputs.as_ref() {
                                let focus = inputs.replacement.read(cx).focus_handle(cx);
                                window.focus(&focus);
                            }
                        }),
                    })),
            )
    }
}

/// 构造面板（编辑器 render 调用）。
impl CodeEditor {
    pub(crate) fn make_search_bar(&self, cx: &mut Context<Self>) -> Option<SearchBar> {
        let inputs = self.search_inputs.clone()?;
        Some(SearchBar {
            inputs,
            state: self.search.clone(),
            theme: self.theme,
            editor: cx.entity(),
        })
    }
}

/// 把焦点还给查询框（按钮点击后调用，避免焦点落在按钮上）。
fn refocus_query(this: &mut CodeEditor, window: &mut Window, cx: &mut Context<CodeEditor>) {
    window.focus(&this.search_query_focus(cx));
}

impl CodeEditor {
    /// 把焦点移到查询输入框（测试与打开面板时用）。
    pub fn focus_search_input(&self, window: &mut Window, cx: &App) {
        if let Some(inputs) = &self.search_inputs {
            inputs.query.read(cx).focus(window);
        }
    }
}
