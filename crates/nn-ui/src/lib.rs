//! NextNote UI 层（GPUI 隔离层）。
//!
//! 职责：主题系统、可复用组件（悬浮滚动条 / 单行输入 + 完整 IME）、
//! syntect 代码高亮桥接与真斜体字体回退。
//! GPUI 的所有使用被隔离在本 crate 与上层 app —— 上游 API 破坏性
//! 变更时只修改这一层。

pub mod components;
pub mod editor;
pub mod export_html;
pub mod highlight_bridge;
pub mod perf;
pub mod scrollbar;
pub mod text_input;
pub mod theme;
pub mod tooltip;

pub use editor::{
    CodeEditor, DocumentMeta, EditorCommand, EditorEvent, EditorPrefs, EditorStatusSnapshot,
};
pub use highlight_bridge::{
    ItalicFontFallback, cached_italic_fallback, cached_italic_fallback_for_family, code_line_runs,
    code_syntax, ensure_italic_fallback, pick_italic_fallback_with_probe,
    push_runs_with_italic_fallback, syntax_set, syntect_theme_name, theme_set,
};
pub use scrollbar::{
    Scrollbar, ScrollbarAxis, ScrollbarState, compute_thumb_metrics, scroll_pos_from_pointer,
};
pub use text_input::{
    TextInput, TextInputChanged, TextInputMoved, TextInputSubmitted, TextInputTab,
};
pub use theme::{
    BODY_FONT_CANDIDATES, DEFAULT_DARK_THEME_ID, DEFAULT_LIGHT_THEME_ID, FONT_SIZE_MAX_UI,
    FONT_SIZE_MIN_UI, MONO_FONT_CANDIDATES, THEMES, Theme, ThemeEntry, ThemeMode, UiPrefs,
    theme_by_id, theme_by_id_or_default, theme_for, theme_for_ids, theme_for_mode,
    theme_for_settings,
};
pub use tooltip::simple_tooltip;
