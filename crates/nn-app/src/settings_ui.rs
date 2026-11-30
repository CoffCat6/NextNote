//! 设置面板（模态覆盖层，改动即时应用并写盘）。
//!
//! 只做展示与输入：取值钳制在 [`nextnote::settings::Settings::sanitize`]，
//! 应用/落盘由 `Root::apply_settings` 统一完成。面板打开时焦点在模态框上，
//! 编辑器不会接收键盘输入；`Ctrl+,` 再次按下、点关闭或点遮罩都可关闭。

use gpui::{CursorStyle, MouseButton, MouseDownEvent, prelude::*, px, rgb};

use nextnote::settings::Settings;
use nn_ui::theme::{MONO_FONT_CANDIDATES, THEMES, Theme, ThemeMode, theme_by_id};

/// 自动保存防抖可选档位（0 = 关闭）。
const AUTOSAVE_STEPS: [u64; 6] = [0, 200, 500, 800, 1500, 3000];

/// 渲染设置面板；面板未打开时返回 None。
pub(super) fn render(
    root: &crate::Root,
    cx: &mut gpui::Context<crate::Root>,
) -> Option<gpui::AnyElement> {
    if !root.settings_open {
        return None;
    }
    let theme = root.theme;
    let settings = &root.settings;

    let mut card = gpui::div()
        .id("settings-card")
        .w(px(560.))
        .p_5()
        .rounded(px(10.))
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
        .child(
            gpui::div()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    gpui::div()
                        .text_size(px(15.))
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
                ),
        )
        .child(section(theme, "外观"));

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
    card = card.child(row(theme, "主题模式", mode_control));

    // 暗色 / 亮色主题 id
    card = card.child(theme_cycle_row(
        theme,
        "暗色主题",
        "settings-dark",
        &settings.theme_id_dark,
        true,
        cx,
    ));
    card = card.child(theme_cycle_row(
        theme,
        "亮色主题",
        "settings-light",
        &settings.theme_id_light,
        false,
        cx,
    ));

    card = card
        .child(section(theme, "编辑"))
        // 等宽字体
        .child(font_cycle_row(theme, &settings.font_family, cx))
        // 字号（同时按比例缩放行高）
        .child(row(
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
        ))
        // 行高
        .child(row(
            theme,
            "行高",
            stepper(
                theme,
                format!("{:.0}", settings.line_height),
                "settings-line-height",
                cx.listener(|root, _: &MouseDownEvent, _, cx| {
                    let min = root.settings.font_size + 2.0;
                    root.settings.line_height =
                        step_f32(root.settings.line_height, -1.0, min, 64.0);
                    root.apply_settings(cx);
                }),
                cx.listener(|root, _: &MouseDownEvent, _, cx| {
                    let min = root.settings.font_size + 2.0;
                    root.settings.line_height = step_f32(root.settings.line_height, 1.0, min, 64.0);
                    root.apply_settings(cx);
                }),
            ),
        ))
        // Tab 宽度
        .child(row(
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
        ))
        // Tab 键行为
        .child(row(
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
        ))
        // 行号
        .child(row(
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
        ))
        .child(row(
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
        ))
        .child(section(theme, "保存"))
        // 自动保存档位
        .child(row(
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
        ))
        // 会话恢复
        .child(row(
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
        ))
        // 说明：设置即时生效并写入 settings.json
        .child(
            gpui::div()
                .text_size(px(10.))
                .text_color(rgb(theme.muted))
                .child("改动即时生效并写入 settings.json；Ctrl+, 关闭"),
        )
        .child(
            gpui::div()
                .flex()
                .justify_end()
                .gap_2()
                .mt_2()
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
        .rounded(px(3.))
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

#[cfg(test)]
mod tests {
    use super::*;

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
}
