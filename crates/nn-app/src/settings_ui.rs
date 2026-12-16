//! 设置面板（模态覆盖层，改动即时应用并写盘）。
//!
//! 只做展示与输入：取值钳制在 [`nextnote::settings::Settings::sanitize`]，
//! 应用/落盘由 `Root::apply_settings` 统一完成。面板打开时焦点在模态框上，
//! 编辑器不会接收键盘输入；`Ctrl+,` 再次按下、点关闭或点遮罩都可关闭。
//!
//! 布局：左侧「分类导航」（外观 / 编辑器 / 视图辅助 / 保存）+ 右侧可滚动内容区，
//! 避免设置项过多时一屏塞满、又无法滚动查看。当前分类记在 `Root.settings_category`。

use gpui::{CursorStyle, MouseButton, MouseDownEvent, prelude::*, px, relative, rgb};

use nextnote::settings::Settings;
use nn_ui::theme::{MONO_FONT_CANDIDATES, THEMES, Theme, ThemeMode, theme_by_id};

/// 自动保存防抖可选档位（0 = 关闭）。
const AUTOSAVE_STEPS: [u64; 6] = [0, 200, 500, 800, 1500, 3000];

/// 长行标尺可选列档位。
const RULER_STEPS: [usize; 5] = [60, 80, 100, 120, 160];

/// 设置面板左侧的分类。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum SettingsCategory {
    #[default]
    Appearance,
    Editor,
    Visual,
    Saving,
}

impl SettingsCategory {
    pub(crate) const ALL: [SettingsCategory; 4] = [
        SettingsCategory::Appearance,
        SettingsCategory::Editor,
        SettingsCategory::Visual,
        SettingsCategory::Saving,
    ];

    pub(crate) fn label(self) -> &'static str {
        match self {
            SettingsCategory::Appearance => "外观",
            SettingsCategory::Editor => "编辑器",
            SettingsCategory::Visual => "视图辅助",
            SettingsCategory::Saving => "保存",
        }
    }
}

/// 渲染设置面板；面板未打开时返回 None。
pub(super) fn render(
    root: &crate::Root,
    cx: &mut gpui::Context<crate::Root>,
) -> Option<gpui::AnyElement> {
    if !root.settings_open {
        return None;
    }
    let theme = root.theme;
    let category = root.settings_category;

    // ---- 顶部标题 + 关闭 ----
    let header = gpui::div()
        .flex()
        .items_center()
        .justify_between()
        .child(
            gpui::div()
                .text_size(px(nn_ui::theme::FS_TITLE))
                .text_color(rgb(theme.fg))
                .child("设置"),
        )
        .child(
            gpui::div()
                .id("settings-close")
                .px_2()
                .cursor(CursorStyle::PointingHand)
                .text_color(rgb(theme.muted))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|root, _: &MouseDownEvent, window, cx| {
                        root.close_settings(window, cx)
                    }),
                )
                .child("×"),
        );

    // ---- 左侧分类导航 ----
    let mut nav = gpui::div()
        .flex()
        .flex_col()
        .gap_1()
        .w(px(96.))
        .flex_shrink_0();
    for (index, item) in SettingsCategory::ALL.into_iter().enumerate() {
        let active = item == category;
        nav = nav.child(
            gpui::div()
                .id(("settings-cat", index))
                .px_2()
                .py_2()
                .rounded(px(4.))
                .bg(rgb(if active { theme.body_bg } else { theme.surface }))
                .text_size(px(12.))
                .text_color(rgb(if active { theme.fg } else { theme.muted }))
                .cursor(CursorStyle::PointingHand)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |root, _: &MouseDownEvent, _, cx| {
                        if root.settings_category != item {
                            root.settings_category = item;
                            cx.notify();
                        }
                    }),
                )
                .child(item.label()),
        );
    }

    // ---- 右侧可滚动内容区 ----
    let mut content = gpui::div()
        .id("settings-content")
        .flex()
        .flex_col()
        .gap_2()
        .flex_1()
        .min_w(px(0.))
        .overflow_y_scroll()
        .pr_1()
        .child(
            gpui::div()
                .text_size(px(13.))
                .text_color(rgb(theme.fg))
                .child(category.label()),
        );
    for entry in category_rows(root, category, cx) {
        content = content.child(entry);
    }

    let body = gpui::div()
        .flex()
        .flex_1()
        .min_h(px(0.))
        .gap_4()
        .child(nav)
        .child(content);

    // ---- 底部：说明 + 恢复默认 / 关闭 ----
    let footer = gpui::div()
        .flex()
        .items_center()
        .justify_between()
        .gap_2()
        .child(
            gpui::div()
                .text_size(px(10.))
                .text_color(rgb(theme.muted))
                .child("改动即时生效并写入 settings.json；Ctrl+, 关闭"),
        )
        .child(
            gpui::div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    pill(theme, "打开 settings.json", false)
                        .id("settings-open-json")
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|root, _: &MouseDownEvent, window, cx| {
                                root.open_settings_file(window, cx)
                            }),
                        ),
                )
                .child(
                    pill(theme, "恢复默认", false)
                        .id("settings-reset")
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|root, _: &MouseDownEvent, _, cx| {
                                root.settings = Settings::default();
                                root.apply_settings(cx);
                            }),
                        ),
                )
                .child(pill(theme, "关闭", true).id("settings-done").on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|root, _: &MouseDownEvent, window, cx| {
                        root.close_settings(window, cx)
                    }),
                )),
        );

    let card = gpui::div()
        .id("settings-card")
        .w(px(680.))
        .h(relative(0.9))
        .max_h(px(760.))
        .p_4()
        .rounded(px(nn_ui::theme::RADIUS_CARD))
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
        .child(body)
        .child(footer);

    Some(
        gpui::div()
            .absolute()
            .top(px(0.))
            .left(px(0.))
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(gpui::rgba(theme.modal_backdrop))
            .track_focus(&root.modal_focus)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|root, _: &MouseDownEvent, window, cx| root.close_settings(window, cx)),
            )
            .child(card)
            .into_any_element(),
    )
}

/// 按分类产出该分类下所有设置行。
fn category_rows(
    root: &crate::Root,
    category: SettingsCategory,
    cx: &mut gpui::Context<crate::Root>,
) -> Vec<gpui::Div> {
    match category {
        SettingsCategory::Appearance => appearance_rows(root, cx),
        SettingsCategory::Editor => editor_rows(root, cx),
        SettingsCategory::Visual => visual_rows(root, cx),
        SettingsCategory::Saving => saving_rows(root, cx),
    }
}

fn appearance_rows(root: &crate::Root, cx: &mut gpui::Context<crate::Root>) -> Vec<gpui::Div> {
    let theme = root.theme;
    let settings = &root.settings;
    let mut rows = vec![section(theme, "主题")];

    // 主题模式：跟随系统 / 亮色 / 暗色
    let mut mode_control = gpui::div().flex().items_center().gap_1();
    for (index, mode) in ThemeMode::ALL.into_iter().enumerate() {
        mode_control = mode_control.child(
            pill(theme, mode.label(), settings.theme_mode == mode_name(mode))
                .id(("settings-mode", index))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |root, _: &MouseDownEvent, _, cx| {
                        root.settings.theme_mode = mode_name(mode).to_string();
                        root.apply_settings(cx);
                    }),
                ),
        );
    }
    rows.push(row(theme, "主题模式", mode_control));

    // 界面语言：中文 / English（即时切换菜单栏等已迁移文案）。
    let mut lang_control = gpui::div().flex().items_center().gap_1();
    for (index, (id, label)) in [("zh", "中文"), ("en", "English")].into_iter().enumerate() {
        lang_control = lang_control.child(
            pill(theme, label, settings.language == id)
                .id(("settings-lang", index))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |root, _: &MouseDownEvent, _, cx| {
                        root.settings.language = id.to_string();
                        root.apply_settings(cx);
                    }),
                ),
        );
    }
    rows.push(row(theme, "语言 / Language", lang_control));
    rows.push(theme_cycle_row(
        theme,
        "暗色主题",
        "settings-dark",
        &settings.theme_id_dark,
        true,
        cx,
    ));
    rows.push(theme_cycle_row(
        theme,
        "亮色主题",
        "settings-light",
        &settings.theme_id_light,
        false,
        cx,
    ));

    rows.push(section(theme, "字体"));
    rows.push(font_cycle_row(theme, &settings.font_family, cx));
    // 字号（同时按比例缩放行高）
    rows.push(row(
        theme,
        "字号",
        stepper(
            theme,
            format!("{:.0}", settings.font_size),
            "settings-font-size",
            cx.listener(|root, _: &MouseDownEvent, _, cx| {
                let old = root.settings.font_size;
                let new = step_f32(old, -1.0, 8.0, 48.0);
                root.settings.font_size = new;
                root.settings.line_height = (root.settings.line_height * new / old.max(1.0))
                    .round()
                    .clamp(new + 2.0, 64.0);
                root.apply_settings(cx);
            }),
            cx.listener(|root, _: &MouseDownEvent, _, cx| {
                let old = root.settings.font_size;
                let new = step_f32(old, 1.0, 8.0, 48.0);
                root.settings.font_size = new;
                root.settings.line_height = (root.settings.line_height * new / old.max(1.0))
                    .round()
                    .clamp(new + 2.0, 64.0);
                root.apply_settings(cx);
            }),
        ),
    ));
    // 行高
    rows.push(row(
        theme,
        "行高",
        stepper(
            theme,
            format!("{:.0}", settings.line_height),
            "settings-line-height",
            cx.listener(|root, _: &MouseDownEvent, _, cx| {
                let min = root.settings.font_size + 2.0;
                root.settings.line_height = step_f32(root.settings.line_height, -1.0, min, 64.0);
                root.apply_settings(cx);
            }),
            cx.listener(|root, _: &MouseDownEvent, _, cx| {
                let min = root.settings.font_size + 2.0;
                root.settings.line_height = step_f32(root.settings.line_height, 1.0, min, 64.0);
                root.apply_settings(cx);
            }),
        ),
    ));
    // 字体连字
    rows.push(row(
        theme,
        "字体连字",
        toggle(
            theme,
            "settings-ligatures",
            "开启",
            "关闭",
            settings.font_ligatures,
            cx.listener(|root, _: &MouseDownEvent, _, cx| {
                root.settings.font_ligatures = true;
                root.apply_settings(cx);
            }),
            cx.listener(|root, _: &MouseDownEvent, _, cx| {
                root.settings.font_ligatures = false;
                root.apply_settings(cx);
            }),
        ),
    ));
    // 字体回退链
    rows.push(row(
        theme,
        "字体回退",
        font_fallback_control(theme, settings, cx),
    ));

    rows
}

fn editor_rows(root: &crate::Root, cx: &mut gpui::Context<crate::Root>) -> Vec<gpui::Div> {
    let theme = root.theme;
    let settings = &root.settings;
    let mut rows = vec![section(theme, "缩进")];

    // Tab 宽度
    rows.push(row(
        theme,
        "Tab 宽度",
        stepper(
            theme,
            format!("{}", settings.tab_width),
            "settings-tab-width",
            cx.listener(|root, _: &MouseDownEvent, _, cx| {
                root.settings.tab_width = root.settings.tab_width.saturating_sub(1).max(1);
                root.apply_settings(cx);
            }),
            cx.listener(|root, _: &MouseDownEvent, _, cx| {
                root.settings.tab_width = (root.settings.tab_width + 1).min(8);
                root.apply_settings(cx);
            }),
        ),
    ));
    // Tab 键行为
    rows.push(row(
        theme,
        "Tab 键",
        toggle(
            theme,
            "settings-insert-spaces",
            "插入空格",
            "插入制表符",
            settings.insert_spaces,
            cx.listener(|root, _: &MouseDownEvent, _, cx| {
                root.settings.insert_spaces = true;
                root.apply_settings(cx);
            }),
            cx.listener(|root, _: &MouseDownEvent, _, cx| {
                root.settings.insert_spaces = false;
                root.apply_settings(cx);
            }),
        ),
    ));

    rows.push(section(theme, "显示"));
    // 行号
    rows.push(row(
        theme,
        "行号",
        toggle(
            theme,
            "settings-line-numbers",
            "显示",
            "隐藏",
            settings.show_line_numbers,
            cx.listener(|root, _: &MouseDownEvent, _, cx| {
                root.settings.show_line_numbers = true;
                root.apply_settings(cx);
            }),
            cx.listener(|root, _: &MouseDownEvent, _, cx| {
                root.settings.show_line_numbers = false;
                root.apply_settings(cx);
            }),
        ),
    ));
    // 自动换行
    rows.push(row(
        theme,
        "自动换行",
        toggle(
            theme,
            "settings-word-wrap",
            "开启",
            "关闭",
            settings.word_wrap,
            cx.listener(|root, _: &MouseDownEvent, _, cx| {
                root.settings.word_wrap = true;
                root.apply_settings(cx);
            }),
            cx.listener(|root, _: &MouseDownEvent, _, cx| {
                root.settings.word_wrap = false;
                root.apply_settings(cx);
            }),
        ),
    ));
    // 软换行悬挂缩进
    rows.push(row(
        theme,
        "悬挂缩进",
        toggle(
            theme,
            "settings-hanging-indent",
            "开启",
            "关闭",
            settings.wrap_hanging_indent,
            cx.listener(|root, _: &MouseDownEvent, _, cx| {
                root.settings.wrap_hanging_indent = true;
                root.apply_settings(cx);
            }),
            cx.listener(|root, _: &MouseDownEvent, _, cx| {
                root.settings.wrap_hanging_indent = false;
                root.apply_settings(cx);
            }),
        ),
    ));

    rows
}

fn visual_rows(root: &crate::Root, cx: &mut gpui::Context<crate::Root>) -> Vec<gpui::Div> {
    let theme = root.theme;
    let settings = &root.settings;
    let mut rows = vec![section(theme, "视图辅助")];

    // 显示空白字符
    rows.push(row(
        theme,
        "空白字符",
        toggle(
            theme,
            "settings-whitespace",
            "显示",
            "隐藏",
            settings.show_whitespace,
            cx.listener(|root, _: &MouseDownEvent, _, cx| {
                root.settings.show_whitespace = true;
                root.apply_settings(cx);
            }),
            cx.listener(|root, _: &MouseDownEvent, _, cx| {
                root.settings.show_whitespace = false;
                root.apply_settings(cx);
            }),
        ),
    ));
    // 行尾空白标记
    rows.push(row(
        theme,
        "行尾空白",
        toggle(
            theme,
            "settings-trailing-ws",
            "标记",
            "不标记",
            settings.show_trailing_whitespace,
            cx.listener(|root, _: &MouseDownEvent, _, cx| {
                root.settings.show_trailing_whitespace = true;
                root.apply_settings(cx);
            }),
            cx.listener(|root, _: &MouseDownEvent, _, cx| {
                root.settings.show_trailing_whitespace = false;
                root.apply_settings(cx);
            }),
        ),
    ));
    // 长行标尺（开关 + 列）
    rows.push(row(
        theme,
        "长行标尺",
        gpui::div()
            .flex()
            .items_center()
            .gap_1()
            .child(toggle(
                theme,
                "settings-ruler",
                "开",
                "关",
                settings.show_ruler,
                cx.listener(|root, _: &MouseDownEvent, _, cx| {
                    root.settings.show_ruler = true;
                    root.apply_settings(cx);
                }),
                cx.listener(|root, _: &MouseDownEvent, _, cx| {
                    root.settings.show_ruler = false;
                    root.apply_settings(cx);
                }),
            ))
            .child(stepper(
                theme,
                format!("{}", settings.ruler_column),
                "settings-ruler-col",
                cx.listener(|root, _: &MouseDownEvent, _, cx| {
                    root.settings.ruler_column = cycle_ruler(root.settings.ruler_column, -1);
                    root.apply_settings(cx);
                }),
                cx.listener(|root, _: &MouseDownEvent, _, cx| {
                    root.settings.ruler_column = cycle_ruler(root.settings.ruler_column, 1);
                    root.apply_settings(cx);
                }),
            )),
    ));

    // 当前行高亮
    rows.push(row(
        theme,
        "当前行高亮",
        toggle(
            theme,
            "settings-current-line",
            "开",
            "关",
            settings.show_current_line,
            cx.listener(|root, _: &MouseDownEvent, _, cx| {
                root.settings.show_current_line = true;
                root.apply_settings(cx);
            }),
            cx.listener(|root, _: &MouseDownEvent, _, cx| {
                root.settings.show_current_line = false;
                root.apply_settings(cx);
            }),
        ),
    ));

    // 缩略图（默认关：占横向空间，按需开启）
    rows.push(row(
        theme,
        "缩略图",
        toggle(
            theme,
            "settings-minimap",
            "开",
            "关",
            settings.show_minimap,
            cx.listener(|root, _: &MouseDownEvent, _, cx| {
                root.settings.show_minimap = true;
                root.apply_settings(cx);
            }),
            cx.listener(|root, _: &MouseDownEvent, _, cx| {
                root.settings.show_minimap = false;
                root.apply_settings(cx);
            }),
        ),
    ));

    // 光标闪烁（关闭后光标常亮）
    rows.push(row(
        theme,
        "光标闪烁",
        toggle(
            theme,
            "settings-cursor-blink",
            "开",
            "关",
            settings.cursor_blink,
            cx.listener(|root, _: &MouseDownEvent, _, cx| {
                root.settings.cursor_blink = true;
                root.apply_settings(cx);
            }),
            cx.listener(|root, _: &MouseDownEvent, _, cx| {
                root.settings.cursor_blink = false;
                root.apply_settings(cx);
            }),
        ),
    ));

    rows
}

fn saving_rows(root: &crate::Root, cx: &mut gpui::Context<crate::Root>) -> Vec<gpui::Div> {
    let theme = root.theme;
    let settings = &root.settings;
    let mut rows = vec![section(theme, "保存")];

    // 自动保存档位
    rows.push(row(
        theme,
        "自动保存",
        stepper(
            theme,
            autosave_label(settings.autosave_delay_ms),
            "settings-autosave",
            cx.listener(|root, _: &MouseDownEvent, _, cx| {
                root.settings.autosave_delay_ms =
                    cycle_autosave(root.settings.autosave_delay_ms, -1);
                root.apply_settings(cx);
            }),
            cx.listener(|root, _: &MouseDownEvent, _, cx| {
                root.settings.autosave_delay_ms =
                    cycle_autosave(root.settings.autosave_delay_ms, 1);
                root.apply_settings(cx);
            }),
        ),
    ));
    // 保存时修剪行尾空白
    rows.push(row(
        theme,
        "保存时修剪行尾空白",
        toggle(
            theme,
            "settings-trim-on-save",
            "开启",
            "关闭",
            settings.trim_trailing_whitespace_on_save,
            cx.listener(|root, _: &MouseDownEvent, _, cx| {
                root.settings.trim_trailing_whitespace_on_save = true;
                root.apply_settings(cx);
            }),
            cx.listener(|root, _: &MouseDownEvent, _, cx| {
                root.settings.trim_trailing_whitespace_on_save = false;
                root.apply_settings(cx);
            }),
        ),
    ));
    // 会话恢复
    rows.push(row(
        theme,
        "会话恢复",
        toggle(
            theme,
            "settings-restore-session",
            "开启",
            "关闭",
            settings.restore_session,
            cx.listener(|root, _: &MouseDownEvent, _, cx| {
                root.settings.restore_session = true;
                root.apply_settings(cx);
            }),
            cx.listener(|root, _: &MouseDownEvent, _, cx| {
                root.settings.restore_session = false;
                root.apply_settings(cx);
            }),
        ),
    ));

    rows
}

// ---------------------------------------------------------------------------
// 渲染辅助
// ---------------------------------------------------------------------------

fn section(theme: Theme, label: &str) -> gpui::Div {
    gpui::div()
        .mt_2()
        .text_size(px(11.))
        .text_color(rgb(theme.muted))
        .child(label.to_string())
}

fn row(theme: Theme, label: &str, control: gpui::Div) -> gpui::Div {
    gpui::div()
        .flex()
        .items_center()
        .justify_between()
        .gap_4()
        .min_h(px(26.))
        .child(
            gpui::div()
                .text_size(px(12.))
                .text_color(rgb(theme.muted))
                .child(label.to_string()),
        )
        .child(control)
}

/// 胶囊按钮（调用方补 `.id` 与点击处理）。
fn pill(theme: Theme, label: impl Into<String>, active: bool) -> gpui::Div {
    gpui::div()
        .px_2()
        .py_1()
        .rounded(px(4.))
        .border_1()
        .border_color(rgb(if active { theme.blue } else { theme.overlay }))
        .bg(rgb(if active { theme.blue } else { theme.body_bg }))
        .text_size(px(11.))
        .text_color(rgb(if active { theme.bg } else { theme.fg }))
        .cursor(CursorStyle::PointingHand)
        .child(label.into())
}

/// 小方块按钮（`−` / `+`，调用方补 `.id` 与点击处理）。
fn step_button(theme: Theme, label: &'static str) -> gpui::Div {
    gpui::div()
        .w(px(22.))
        .h(px(20.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(nn_ui::theme::RADIUS_ROW))
        .border_1()
        .border_color(rgb(theme.overlay))
        .bg(rgb(theme.body_bg))
        .text_size(px(12.))
        .text_color(rgb(theme.fg))
        .cursor(CursorStyle::PointingHand)
        .child(label)
}

/// 数值显示（固定宽度，避免加减按钮跳动）。
fn value_chip(theme: Theme, text: String) -> gpui::Div {
    gpui::div()
        .min_w(px(56.))
        .max_w(px(190.))
        .overflow_hidden()
        .whitespace_nowrap()
        .text_ellipsis()
        .h(px(20.))
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(11.))
        .text_color(rgb(theme.fg))
        .child(text)
}

fn stepper(
    theme: Theme,
    value: String,
    id: &'static str,
    on_minus: impl Fn(&MouseDownEvent, &mut gpui::Window, &mut gpui::App) + 'static,
    on_plus: impl Fn(&MouseDownEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> gpui::Div {
    gpui::div()
        .flex()
        .items_center()
        .gap_1()
        .child(
            step_button(theme, "−")
                .id(id)
                .on_mouse_down(MouseButton::Left, on_minus),
        )
        .child(value_chip(theme, value))
        .child(
            step_button(theme, "+")
                .id((id, 1usize))
                .on_mouse_down(MouseButton::Left, on_plus),
        )
}

fn toggle(
    theme: Theme,
    id: &'static str,
    on_label: &'static str,
    off_label: &'static str,
    first_active: bool,
    on_click: impl Fn(&MouseDownEvent, &mut gpui::Window, &mut gpui::App) + 'static,
    off_click: impl Fn(&MouseDownEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> gpui::Div {
    gpui::div()
        .flex()
        .items_center()
        .gap_1()
        .child(
            pill(theme, on_label, first_active)
                .id(id)
                .on_mouse_down(MouseButton::Left, on_click),
        )
        .child(
            pill(theme, off_label, !first_active)
                .id((id, 1usize))
                .on_mouse_down(MouseButton::Left, off_click),
        )
}

fn theme_cycle_row(
    theme: Theme,
    label: &str,
    id: &'static str,
    current: &str,
    dark: bool,
    cx: &mut gpui::Context<crate::Root>,
) -> gpui::Div {
    row(
        theme,
        label,
        gpui::div()
            .flex()
            .items_center()
            .gap_1()
            .child(step_button(theme, "◀").id((id, 0usize)).on_mouse_down(
                MouseButton::Left,
                cx.listener(move |root, _: &MouseDownEvent, _, cx| {
                    let current = id_value(root, dark).to_string();
                    let next = cycle_theme(&current, dark, -1);
                    set_theme_id(root, dark, next);
                    root.apply_settings(cx);
                }),
            ))
            .child(value_chip(
                theme,
                theme_display_name(theme_by_id(current).map(|entry| entry.name)),
            ))
            .child(step_button(theme, "▶").id((id, 1usize)).on_mouse_down(
                MouseButton::Left,
                cx.listener(move |root, _: &MouseDownEvent, _, cx| {
                    let current = id_value(root, dark).to_string();
                    let next = cycle_theme(&current, dark, 1);
                    set_theme_id(root, dark, next);
                    root.apply_settings(cx);
                }),
            )),
    )
}

fn font_cycle_row(theme: Theme, current: &str, cx: &mut gpui::Context<crate::Root>) -> gpui::Div {
    row(
        theme,
        "字体",
        gpui::div()
            .flex()
            .items_center()
            .gap_1()
            .child(
                step_button(theme, "◀")
                    .id("settings-font-prev")
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|root, _: &MouseDownEvent, _, cx| {
                            root.settings.font_family = cycle_font(&root.settings.font_family, -1);
                            refresh_fallbacks(root);
                            root.apply_settings(cx);
                        }),
                    ),
            )
            .child(value_chip(theme, current.to_string()))
            .child(
                step_button(theme, "▶")
                    .id("settings-font-next")
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|root, _: &MouseDownEvent, _, cx| {
                            root.settings.font_family = cycle_font(&root.settings.font_family, 1);
                            refresh_fallbacks(root);
                            root.apply_settings(cx);
                        }),
                    ),
            ),
    )
}

// ---------------------------------------------------------------------------
// 纯逻辑（可单测）
// ---------------------------------------------------------------------------

fn mode_name(mode: ThemeMode) -> &'static str {
    match mode {
        ThemeMode::System => "system",
        ThemeMode::Light => "light",
        ThemeMode::Dark => "dark",
    }
}

fn id_value(root: &crate::Root, dark: bool) -> &str {
    if dark {
        &root.settings.theme_id_dark
    } else {
        &root.settings.theme_id_light
    }
}

fn set_theme_id(root: &mut crate::Root, dark: bool, id: String) {
    if dark {
        root.settings.theme_id_dark = id;
    } else {
        root.settings.theme_id_light = id;
    }
}

/// 在亮 / 暗族内循环主题 id（未知 id 从族首开始）。
fn cycle_theme(current: &str, dark: bool, delta: isize) -> String {
    let ids: Vec<&'static str> = THEMES
        .iter()
        .filter(|entry| entry.dark == dark)
        .map(|entry| entry.id)
        .collect();
    if ids.is_empty() {
        return current.to_string();
    }
    let index = ids.iter().position(|id| *id == current).unwrap_or(0);
    let next = (index as isize + delta).rem_euclid(ids.len() as isize) as usize;
    ids[next].to_string()
}

fn theme_display_name(name: Option<&'static str>) -> String {
    name.unwrap_or("未知主题").to_string()
}

/// 在等宽字体候选里循环（当前字体不在候选里时从第一个开始）。
fn cycle_font(current: &str, delta: isize) -> String {
    let len = MONO_FONT_CANDIDATES.len() as isize;
    let index = MONO_FONT_CANDIDATES
        .iter()
        .position(|font| *font == current)
        .unwrap_or(0);
    let next = (index as isize + delta).rem_euclid(len) as usize;
    MONO_FONT_CANDIDATES[next].to_string()
}

fn step_f32(value: f32, delta: f32, min: f32, max: f32) -> f32 {
    (value + delta).clamp(min, max).round()
}

fn cycle_autosave(current: u64, delta: isize) -> u64 {
    let index = AUTOSAVE_STEPS
        .iter()
        .position(|step| *step == current)
        .unwrap_or_else(|| {
            // 手改过的非标准值：先落到绝对差最小的档位，再按方向循环
            AUTOSAVE_STEPS
                .iter()
                .enumerate()
                .min_by_key(|(_, step)| step.abs_diff(current))
                .map(|(index, _)| index)
                .unwrap_or(0)
        });
    let next = (index as isize + delta).rem_euclid(AUTOSAVE_STEPS.len() as isize) as usize;
    AUTOSAVE_STEPS[next]
}

fn autosave_label(ms: u64) -> String {
    if ms == 0 {
        "关闭".to_string()
    } else {
        format!("{ms} ms")
    }
}

fn cycle_ruler(current: usize, delta: isize) -> usize {
    let index = RULER_STEPS
        .iter()
        .position(|step| *step == current)
        .unwrap_or_else(|| {
            RULER_STEPS
                .iter()
                .enumerate()
                .min_by_key(|(_, step)| step.abs_diff(current))
                .map(|(index, _)| index)
                .unwrap_or(0)
        });
    let next = (index as isize + delta).rem_euclid(RULER_STEPS.len() as isize) as usize;
    RULER_STEPS[next]
}

/// 主字体变化后，把新主字体从回退链里剔除（其余选择保留）。
fn refresh_fallbacks(root: &mut crate::Root) {
    if root.settings.font_fallbacks.is_empty() {
        return;
    }
    let primary = root.settings.font_family.clone();
    root.settings.font_fallbacks.retain(|font| font != &primary);
    normalize_fallback(&mut root.settings.font_fallbacks);
}

/// 切换某个候选字体是否在回退链中，并保持候选顺序。
fn toggle_fallback(chain: &mut Vec<String>, candidate: &str) {
    if let Some(pos) = chain.iter().position(|font| font == candidate) {
        chain.remove(pos);
    } else {
        chain.push(candidate.to_string());
    }
    normalize_fallback(chain);
}

/// 回退链规范化：按候选表顺序排序并去重（未知字体排在末尾）。
fn normalize_fallback(chain: &mut Vec<String>) {
    chain.sort_by_key(|font| {
        MONO_FONT_CANDIDATES
            .iter()
            .position(|candidate| candidate == font)
            .unwrap_or(usize::MAX)
    });
    chain.dedup();
}

/// 候选字体在按钮上的短名。
fn font_short(name: &str) -> &str {
    match name {
        "Maple Mono NF CN" => "Maple",
        "Noto Sans Mono CJK SC" => "Noto Mono",
        "DejaVu Sans Mono" => "DejaVu",
        other => other,
    }
}

/// 字体回退链控件：逐个等宽候选可勾选（选中即加入回退链，按候选顺序）。
fn font_fallback_control(
    theme: Theme,
    settings: &Settings,
    cx: &mut gpui::Context<crate::Root>,
) -> gpui::Div {
    let primary = settings.font_family.clone();
    let mut control = gpui::div().flex().items_center().gap_1();
    let mut any_candidate = false;
    for (index, candidate) in MONO_FONT_CANDIDATES.iter().enumerate() {
        if *candidate == primary {
            continue;
        }
        any_candidate = true;
        let active = settings.font_fallbacks.iter().any(|font| font == candidate);
        let candidate = candidate.to_string();
        control = control.child(
            pill(theme, font_short(&candidate), active)
                .id(("settings-fallback", index))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |root, _: &MouseDownEvent, _, cx| {
                        toggle_fallback(&mut root.settings.font_fallbacks, &candidate);
                        root.apply_settings(cx);
                    }),
                ),
        );
    }
    if !any_candidate {
        control = control.child(
            gpui::div()
                .text_size(px(11.))
                .text_color(rgb(theme.muted))
                .child("（无其他等宽候选）"),
        );
    }
    control
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_category_has_a_label_and_is_listed() {
        assert_eq!(SettingsCategory::ALL.len(), 4);
        for category in SettingsCategory::ALL {
            assert!(!category.label().is_empty());
        }
        // 默认落在外观分类
        assert_eq!(SettingsCategory::default(), SettingsCategory::Appearance);
    }

    #[test]
    fn theme_cycle_stays_in_family_and_wraps() {
        let darks: Vec<&str> = THEMES
            .iter()
            .filter(|entry| entry.dark)
            .map(|entry| entry.id)
            .collect();
        let lights: Vec<&str> = THEMES
            .iter()
            .filter(|entry| !entry.dark)
            .map(|entry| entry.id)
            .collect();
        // 向前 / 向后一圈回到原处，且不会跨到另一族
        let first = darks[0];
        let second = darks[1 % darks.len()];
        assert_eq!(cycle_theme(first, true, 1), second);
        assert_eq!(cycle_theme(second, true, -1), first);
        let mut id = first.to_string();
        for _ in 0..darks.len() {
            id = cycle_theme(&id, true, 1);
            assert!(darks.contains(&id.as_str()));
        }
        assert_eq!(id, first);
        // 亮色族同理，且未知 id 不 panic
        let light = lights[0];
        assert_eq!(cycle_theme(light, false, -1), *lights.last().unwrap());
        assert!(lights.contains(&cycle_theme("no-such-theme", false, 1).as_str()));
    }

    #[test]
    fn font_cycle_wraps_within_candidates() {
        let first = MONO_FONT_CANDIDATES[0];
        let second = MONO_FONT_CANDIDATES[1];
        assert_eq!(cycle_font(first, 1), second);
        assert_eq!(cycle_font(second, -1), first);
        assert_eq!(
            cycle_font("Custom Font", 1),
            MONO_FONT_CANDIDATES[1],
            "未知字体按索引 0 起步"
        );
        let mut font = first.to_string();
        for _ in 0..MONO_FONT_CANDIDATES.len() {
            font = cycle_font(&font, 1);
        }
        assert_eq!(font, first);
    }

    #[test]
    fn numeric_steps_clamp_and_round() {
        assert_eq!(step_f32(14.0, 1.0, 8.0, 48.0), 15.0);
        assert_eq!(step_f32(48.0, 1.0, 8.0, 48.0), 48.0);
        assert_eq!(step_f32(8.0, -1.0, 8.0, 48.0), 8.0);
        assert_eq!(step_f32(14.4, 0.0, 8.0, 48.0), 14.0);
    }

    #[test]
    fn autosave_cycle_covers_steps_and_handles_custom_values() {
        assert_eq!(autosave_label(0), "关闭");
        assert_eq!(autosave_label(800), "800 ms");
        assert_eq!(cycle_autosave(0, 1), 200);
        assert_eq!(cycle_autosave(200, -1), 0);
        assert_eq!(cycle_autosave(3000, 1), 0, "末尾应绕回关闭");
        assert_eq!(cycle_autosave(0, -1), 3000);
        // 非标准档位：先落到最接近的档位（900 → 800），再按方向循环，而不是 panic
        assert_eq!(cycle_autosave(900, 1), 1500);
        assert_eq!(cycle_autosave(900, -1), 500);
        assert_eq!(cycle_autosave(99_999, 1), 0);
    }

    #[test]
    fn ruler_cycle_covers_steps_and_handles_custom_values() {
        assert_eq!(cycle_ruler(80, 1), 100);
        assert_eq!(cycle_ruler(100, -1), 80);
        assert_eq!(cycle_ruler(160, 1), 60, "末尾绕回首档");
        assert_eq!(cycle_ruler(60, -1), 160);
        // 非标准档位落到最近的档位（110 → 100）再循环
        assert_eq!(cycle_ruler(110, 1), 120);
        // 极小值落到最近档（1 → 60）再 +1
        assert_eq!(cycle_ruler(1, 1), 80);
    }

    #[test]
    fn fallback_chain_toggles_and_normalizes() {
        let mut chain = Vec::new();
        toggle_fallback(&mut chain, "DejaVu Sans Mono");
        toggle_fallback(&mut chain, "Noto Sans Mono CJK SC");
        // 规范化后按候选表顺序：Noto 在 DejaVu 之前
        assert_eq!(chain, vec!["Noto Sans Mono CJK SC", "DejaVu Sans Mono"]);
        // 再次点击移出
        toggle_fallback(&mut chain, "Noto Sans Mono CJK SC");
        assert_eq!(chain, vec!["DejaVu Sans Mono"]);

        // 短名映射
        assert_eq!(font_short("Maple Mono NF CN"), "Maple");
        assert_eq!(font_short("DejaVu Sans Mono"), "DejaVu");
        assert_eq!(font_short("Custom"), "Custom");
    }
}
