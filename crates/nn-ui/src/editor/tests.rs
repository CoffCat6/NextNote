//! 键盘链路端到端测试：在 headless 上下文里走真实的
//! `dispatch_keystroke → keymap / 输入处理器 → nn-engine` 路径。
//!
//! 这些测试存在的理由：M0 spike 的"窗口能画出来但敲键盘没反应"类故障，
//! 渲染正常时靠肉眼和日志都发现不了——必须用真实的按键派发来验证。

use gpui::{
    Modifiers, MouseButton, TestAppContext, VisualTestContext, WindowAppearance, point, prelude::*,
    px,
};
use nn_core::{EncodingId, Language, LineEnding, TextDocument, detect_language};

use super::{CodeEditor, DocumentMeta, EditorEvent};

const LANG_RUST: fn() -> &'static Language = || detect_language("main.rs", "");

fn rust_meta() -> DocumentMeta {
    DocumentMeta {
        path: None,
        encoding: EncodingId::Utf8,
        eol: LineEnding::Lf,
        language: LANG_RUST(),
    }
}

fn bind_keys(cx: &mut gpui::App) {
    cx.bind_keys(super::keybindings());
}

/// 把编辑器放进一个可渲染的根视图（测试用）。
struct Root {
    editor: gpui::Entity<CodeEditor>,
}

impl gpui::Render for Root {
    fn render(&mut self, _: &mut gpui::Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
        gpui::div().size_full().child(self.editor.clone())
    }
}

/// 建一个带窗口的编辑器：绑定键位 → 建实体 → 开窗 → 聚焦 → 画首帧
/// （paint 阶段才会注册输入处理器，必须跑过一帧）。
async fn open(
    cx: &mut TestAppContext,
    text: &str,
) -> (VisualTestContext, gpui::Entity<CodeEditor>) {
    cx.update(bind_keys);
    let theme = crate::theme::theme_for(WindowAppearance::Dark);
    let meta = rust_meta();
    let editor =
        cx.update(|cx| cx.new(|cx| CodeEditor::new(TextDocument::new(text), meta, theme, cx)));
    let editor_for_root = editor.clone();
    let window = cx.add_window(move |_, _| Root {
        editor: editor_for_root.clone(),
    });
    let mut cx = VisualTestContext::from_window(window.into(), cx);
    cx.update(|window, cx| {
        editor.read(cx).focus(window);
        let _ = window.draw(cx);
    });
    (cx, editor)
}

#[gpui::test]
async fn typing_text_through_real_key_dispatch(cx: &mut TestAppContext) {
    let (mut cx, editor) = open(cx, "").await;
    cx.simulate_input("hello");
    let text = editor.read_with(&cx, |e, _| e.text());
    assert_eq!(text, "hello");
    let _ = editor.update(&mut cx, |e, _| e.cursor_offset());
}

#[gpui::test]
async fn backspace_deletes_one_grapheme(cx: &mut TestAppContext) {
    let (mut cx, editor) = open(cx, "abc").await;
    // 光标初始在 0；End 到行尾再退格
    cx.simulate_keystrokes("end");
    assert_eq!(editor.read_with(&cx, |e, _| e.cursor_offset()), 3);
    cx.simulate_keystrokes("backspace");
    assert_eq!(editor.read_with(&cx, |e, _| e.text()), "ab");
}

#[gpui::test]
async fn cjk_input_lands_as_whole_characters(cx: &mut TestAppContext) {
    let (mut cx, editor) = open(cx, "").await;
    cx.simulate_input("你好");
    assert_eq!(editor.read_with(&cx, |e, _| e.text()), "你好");
    // 退格按字素删除整个汉字（3 字节），不是 1 字节
    cx.simulate_keystrokes("backspace");
    assert_eq!(editor.read_with(&cx, |e, _| e.text()), "你");
}

#[gpui::test]
async fn undo_redo_roundtrip(cx: &mut TestAppContext) {
    let (mut cx, editor) = open(cx, "").await;
    cx.simulate_input("abc");
    cx.simulate_keystrokes("secondary-z");
    assert_eq!(editor.read_with(&cx, |e, _| e.text()), "");
    cx.simulate_keystrokes("secondary-y");
    assert_eq!(editor.read_with(&cx, |e, _| e.text()), "abc");
}

#[gpui::test]
async fn enter_creates_new_line_and_auto_indents(cx: &mut TestAppContext) {
    let (mut cx, editor) = open(cx, "fn main() {\n").await;
    cx.simulate_keystrokes("end");
    cx.simulate_keystrokes("enter");
    let text = editor.read_with(&cx, |e, _| e.text());
    // 在第 0 行末 Enter：新行继承缩进，且上一行以 { 结尾 → 追加 4 空格；
    // 原文末尾的空行仍在（Enter 是在行间插入，不吞后续内容）
    assert_eq!(text, "fn main() {\n    \n");
    assert_eq!(editor.read_with(&cx, |e, _| e.line_col()), (2, 5));
}

#[gpui::test]
async fn changed_event_is_emitted_on_edit(cx: &mut TestAppContext) {
    let (mut cx, editor) = open(cx, "").await;
    let mut events = cx.events(&editor);
    cx.simulate_input("x");
    let event = futures::StreamExt::next(&mut events).await;
    assert!(matches!(event, Some(EditorEvent::Changed)));
    let text = editor.read_with(&cx, |e, _| e.text());
    assert_eq!(text, "x");
}

// ---------------------------------------------------------------------------
// 查找 / 替换
// ---------------------------------------------------------------------------

async fn open_with_search(
    cx: &mut TestAppContext,
    text: &str,
    query: &str,
) -> (VisualTestContext, gpui::Entity<CodeEditor>) {
    let (mut cx, editor) = open(cx, text).await;
    cx.simulate_keystrokes("secondary-f");
    editor.update(&mut cx, |editor, cx| editor.set_search_query(query, cx));
    (cx, editor)
}

#[gpui::test]
async fn find_counts_matches_and_selects_first_after_cursor(cx: &mut TestAppContext) {
    let (cx, editor) = open_with_search(cx, "foo bar foo baz foo", "foo").await;
    let state = editor.read_with(&cx, |e, _| e.search.clone());
    assert_eq!(state.matches.len(), 3);
    assert_eq!(state.matches[0], 0..3);
    assert!(state.open);
}

#[gpui::test]
async fn find_is_case_insensitive_by_default(cx: &mut TestAppContext) {
    let (cx, editor) = open_with_search(cx, "Foo foo FOO", "foo").await;
    let count = editor.read_with(&cx, |e, _| e.search.matches.len());
    assert_eq!(count, 3);
}

#[gpui::test]
async fn find_next_wraps_around(cx: &mut TestAppContext) {
    let (mut cx, editor) = open_with_search(cx, "a b a b", "b").await;
    // 面板打开时已选中光标后的第一个匹配
    assert_eq!(editor.read_with(&cx, |e, _| e.selection()), 2..3);
    // 焦点在查询输入框：Enter 走 TextInput 的 keymap
    cx.update(|window, cx| {
        editor.read(cx).focus_search_input(window, cx);
    });
    cx.simulate_keystrokes("enter");
    assert_eq!(editor.read_with(&cx, |e, _| e.selection()), 6..7);
    // 循环回第一个
    cx.simulate_keystrokes("enter");
    assert_eq!(editor.read_with(&cx, |e, _| e.selection()), 2..3);
}

#[gpui::test]
async fn regex_find_reports_invalid_pattern(cx: &mut TestAppContext) {
    let (mut cx, editor) = open_with_search(cx, "abc", "(").await;
    editor.update(&mut cx, |editor, cx| {
        editor.search.use_regex = true;
        editor.recompute_matches(cx);
    });
    let (invalid, count) = editor.read_with(&cx, |e, _| (e.search.invalid, e.search.matches.len()));
    assert!(invalid);
    assert_eq!(count, 0);
}

#[gpui::test]
async fn replace_all_replaces_every_match(cx: &mut TestAppContext) {
    let (mut cx, editor) = open_with_search(cx, "cat dog cat", "cat").await;
    editor.update(&mut cx, |editor, cx| {
        editor.set_search_replacement("bird", cx);
        editor.replace_all(cx)
    });
    assert_eq!(editor.read_with(&cx, |e, _| e.text()), "bird dog bird");
    // 全部替换可撤销（经真实按键：焦点回到编辑器后 Ctrl+Z）
    cx.update(|window, cx| {
        editor.read(cx).focus(window);
    });
    cx.simulate_keystrokes("secondary-z");
    assert_eq!(editor.read_with(&cx, |e, _| e.text()), "cat dog cat");
}

#[gpui::test]
async fn replace_current_replaces_selected_match(cx: &mut TestAppContext) {
    let (mut cx, editor) = open_with_search(cx, "xx yy xx", "yy").await;
    editor.update(&mut cx, |editor, cx| {
        editor.set_search_replacement("zz", cx)
    });
    // 输入查询时已自动选中首个匹配 → 直接替换
    editor.update(&mut cx, |editor, cx| {
        assert!(editor.replace_current(cx));
    });
    assert_eq!(editor.read_with(&cx, |e, _| e.text()), "xx zz xx");
}

#[gpui::test]
async fn replace_current_skips_when_not_on_match(cx: &mut TestAppContext) {
    let (mut cx, editor) = open_with_search(cx, "xx yy xx", "xx").await;
    editor.update(&mut cx, |editor, cx| {
        editor.set_search_replacement("zz", cx);
        // 把光标移到不在任何匹配上的位置（"xx " 之后）
        editor.sel = nn_engine::Selection::collapsed(3);
        // 光标不在匹配上 → 只跳转不替换
        assert!(!editor.replace_current(cx));
    });
    assert_eq!(editor.read_with(&cx, |e, _| e.text()), "xx yy xx");
    // 跳到了第二个匹配
    assert_eq!(editor.read_with(&cx, |e, _| e.selection()), 6..8);
}

#[gpui::test]
async fn escape_closes_search(cx: &mut TestAppContext) {
    let (mut cx, editor) = open_with_search(cx, "abc", "b").await;
    assert!(editor.read_with(&cx, |e, _| e.search.open));
    // 焦点在查询输入框；Esc 需要回到编辑器上下文
    cx.update(|window, cx| {
        editor.read(cx).focus(window);
    });
    cx.simulate_keystrokes("escape");
    assert!(!editor.read_with(&cx, |e, _| e.search.open));
}

// ---------------------------------------------------------------------------
// IME 组词（中文输入的核心路径；真实崩溃曾发生在此）
// ---------------------------------------------------------------------------

/// 模拟 fcitx5 的组词时序：逐次 replace_and_mark_text_in_range 更新预编辑，
/// 最后 replace_text_in_range 提交。断言不 panic 且文本/光标正确。
#[gpui::test]
async fn ime_composition_then_commit(cx: &mut TestAppContext) {
    use gpui::EntityInputHandler;
    let (mut cx, editor) = open(cx, "").await;

    // 1) 开始组词 "n" → "ni" → "nihao"（预编辑串不断变长）
    for draft in ["n", "ni", "nih", "niha", "nihao"] {
        cx.update(|window, cx| {
            editor.update(cx, |editor, cx| {
                editor.replace_and_mark_text_in_range(None, draft, None, window, cx);
            });
        });
        let text = editor.read_with(&cx, |e, _| e.text());
        assert_eq!(text, draft, "组词期间文本应为最新预编辑串");
    }

    // 2) 提交为中文（IME 把预编辑串换成候选字）
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            editor.replace_text_in_range(None, "你好", window, cx);
        });
    });
    assert_eq!(editor.read_with(&cx, |e, _| e.text()), "你好");
    assert_eq!(
        editor.read_with(&cx, |e, _| e.cursor_offset()),
        "你好".len()
    );
    // 提交后不得残留组词范围
    assert!(editor.read_with(&cx, |e, _| e.marked_range_is_none()));
}

/// 组词中途带 new_selected_range_utf16（候选框内移动光标）。
#[gpui::test]
async fn ime_composition_with_selected_range(cx: &mut TestAppContext) {
    use gpui::EntityInputHandler;
    let (mut cx, editor) = open(cx, "前缀").await;
    editor.update(&mut cx, |editor, cx| {
        editor.set_cursor_for_test("前缀".len(), cx)
    });

    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            // 相对新文本 "nihao" 的偏移 2（= 字符 'h' 之后）
            editor.replace_and_mark_text_in_range(None, "nihao", Some(2..2), window, cx);
        });
    });
    let (text, cursor) = editor.read_with(&cx, |e, _| (e.text(), e.cursor_offset()));
    assert_eq!(text, "前缀nihao");
    // 光标应落在组词起点 + 2 字节，而不是越界值
    assert_eq!(cursor, "前缀".len() + 2, "text={text:?}");
}

/// 大量中文输入（模拟长文档里的持续输入，曾触发 310 > 306 越界）。
#[gpui::test]
async fn many_cjk_commits_do_not_panic(cx: &mut TestAppContext) {
    use gpui::EntityInputHandler;
    let (mut cx, editor) = open(cx, "").await;
    for word in ["第一段中文", "第二段更长的中文内容", "第三段"] {
        cx.update(|window, cx| {
            editor.update(cx, |editor, cx| {
                editor.replace_and_mark_text_in_range(None, word, None, window, cx);
            });
        });
        cx.update(|window, cx| {
            editor.update(cx, |editor, cx| {
                editor.replace_text_in_range(None, word, window, cx);
            });
        });
    }
    let text = editor.read_with(&cx, |e, _| e.text());
    assert!(text.contains("第三段"), "text={text:?}");
    // 光标必须在文档范围内
    let (cursor, len) = editor.read_with(&cx, |e, _| (e.cursor_offset(), e.doc_len()));
    assert!(cursor <= len, "cursor={cursor} len={len}");
}

/// 回归：Shift+Right 选中后输入应覆盖选区（曾出现插入而非覆盖）。
#[gpui::test]
async fn select_then_type_replaces_selection(cx: &mut TestAppContext) {
    let (mut cx, editor) = open(cx, "abcd").await;
    cx.simulate_keystrokes("shift-right shift-right");
    assert_eq!(editor.read_with(&cx, |e, _| e.selection()), 0..2);
    cx.simulate_input("X");
    let text = editor.read_with(&cx, |e, _| e.text());
    assert_eq!(text, "Xcd", "选中 ab 后输入 X 应覆盖");
}

/// 回归：Enter 在 `{` 结尾行应自动缩进。
#[gpui::test]
async fn enter_after_open_brace_indents(cx: &mut TestAppContext) {
    let (mut cx, editor) = open(cx, "fn f() {").await;
    cx.simulate_keystrokes("end enter");
    assert_eq!(editor.read_with(&cx, |e, _| e.text()), "fn f() {\n    ");
}

// ---------------------------------------------------------------------------
// 会话恢复 / 标签切换依赖的视图状态（多标签）
// ---------------------------------------------------------------------------

/// 回归：会话里存的是 0 起行列，恢复时不能再减一（曾整体上移一行一列）。
#[gpui::test]
async fn restore_cursor_takes_zero_based_line_and_col(cx: &mut TestAppContext) {
    let (mut cx, editor) = open(cx, "aa\nbbbbb\ncc").await;
    editor.update(&mut cx, |e, cx| e.restore_cursor(1, 3, cx));
    assert_eq!(editor.read_with(&cx, |e, _| e.line_col()), (2, 4));
    // 越界（行、列）钳到文档末尾，不 panic
    editor.update(&mut cx, |e, cx| e.restore_cursor(99, 99, cx));
    let (line, col) = editor.read_with(&cx, |e, _| e.line_col());
    assert_eq!(line, 3, "col={col}");
}

/// 恢复首个可见行：标签切换 / 会话恢复后视口回到上次位置。
#[gpui::test]
async fn set_scroll_line_restores_first_visible_line(cx: &mut TestAppContext) {
    let text = (0..100).map(|i| format!("line {i}\n")).collect::<String>();
    let (mut cx, editor) = open(cx, &text).await;
    editor.update(&mut cx, |e, cx| e.set_scroll_line(42, cx));
    assert_eq!(editor.read_with(&cx, |e, _| e.scroll_line()), 42);
    // 超过内容高度：按文档行数钳制（渲染层再按视口钳一次），不 panic、不越界
    editor.update(&mut cx, |e, cx| e.set_scroll_line(10_000, cx));
    let (scroll, lines) = editor.read_with(&cx, |e, _| (e.scroll_line(), e.doc.line_count()));
    assert!(
        scroll > 42 && scroll < lines,
        "scroll={scroll} lines={lines}"
    );
}

/// 另存为：路径与语言随扩展名更新（未命名 → .rs 后应高亮 Rust）。
#[gpui::test]
async fn set_path_updates_path_and_language(cx: &mut TestAppContext) {
    let (mut cx, editor) = open(cx, "fn main() {}").await;
    let before = editor.read_with(&cx, |e, _| e.meta().language.id.to_string());
    assert_eq!(before, "rust"); // open() 用 main.rs 元信息
    let path = std::path::PathBuf::from("/tmp/notes.md");
    editor.update(&mut cx, |e, cx| e.set_path(path.clone(), cx));
    let (lang, saved_path) = editor.read_with(&cx, |e, _| {
        (e.meta().language.id.to_string(), e.meta().path.clone())
    });
    assert_eq!(lang, "markdown");
    assert_eq!(saved_path, Some(path));
}

/// 恢复快照：正文替换、光标归零、标记为脏。
#[gpui::test]
async fn restore_text_replaces_content_and_marks_dirty(cx: &mut TestAppContext) {
    let (mut cx, editor) = open(cx, "旧内容").await;
    editor.update(&mut cx, |e, cx| e.restore_text("恢复的标题\n正文", cx));
    let (text, dirty, cursor) =
        editor.read_with(&cx, |e, _| (e.text(), e.is_dirty(), e.cursor_offset()));
    assert_eq!(text, "恢复的标题\n正文");
    assert!(dirty, "恢复出来的内容必须标脏，等待用户保存");
    assert_eq!(cursor, 0);
    // 撤销历史被清空：恢复后 Ctrl+Z 不应把旧文档带回来
    cx.simulate_keystrokes("secondary-z");
    assert_eq!(
        editor.read_with(&cx, |e, _| e.text()),
        "恢复的标题\n正文",
        "恢复后撤销历史应为空"
    );
    cx.simulate_keystrokes("end");
    let first_line_end = text.find('\n').unwrap_or(text.len());
    assert_eq!(
        editor.read_with(&cx, |e, _| e.cursor_offset()),
        first_line_end
    );
}

// ---------------------------------------------------------------------------
// 滚动条（真实鼠标事件链路）
// ---------------------------------------------------------------------------

/// 拖动右侧滚动条滑块应改变编辑器滚动位置（元素 / 命中测试 / 拖拽状态
/// 都在真实窗口里跑一遍）。
#[gpui::test]
async fn dragging_scrollbar_thumb_scrolls_editor(cx: &mut TestAppContext) {
    let text = (0..300).map(|i| format!("line {i}\n")).collect::<String>();
    let (mut cx, editor) = open(cx, &text).await;
    let bounds = editor
        .read_with(&cx, |e, _| e.element_bounds.get())
        .expect("首帧应写入布局边界");
    // 滑块初始位于顶部：轨道左右各 4px 内边距，滑块最小长 32px
    let x = bounds.origin.x + bounds.size.width - px(6.);
    let y = bounds.origin.y + px(20.);
    cx.simulate_mouse_down(point(x, y), MouseButton::Left, Modifiers::default());
    cx.simulate_mouse_move(
        point(x, y + px(120.)),
        Some(MouseButton::Left),
        Modifiers::default(),
    );
    cx.simulate_mouse_up(
        point(x, y + px(120.)),
        MouseButton::Left,
        Modifiers::default(),
    );
    let (scroll, max) = editor.read_with(&cx, |e, _| (e.scroll.offset(), e.scroll.max()));
    assert!(max > 0.0, "长文档应有可滚动空间");
    assert!(scroll > 0.0, "拖动滑块后应滚动，scroll={scroll}");
    assert!(scroll <= max, "滚动位置不能超过上限");
}

/// 滚轮滚动后，滚动条读到的位置与内容偏移一致。
#[gpui::test]
async fn wheel_scroll_updates_shared_scroll_state(cx: &mut TestAppContext) {
    use gpui::{ScrollDelta, ScrollWheelEvent, TouchPhase};
    let text = (0..300).map(|i| format!("line {i}\n")).collect::<String>();
    let (mut cx, editor) = open(cx, &text).await;
    let bounds = editor
        .read_with(&cx, |e, _| e.element_bounds.get())
        .expect("首帧应写入布局边界");
    cx.simulate_event(ScrollWheelEvent {
        position: bounds.origin + point(px(40.), px(40.)),
        delta: ScrollDelta::Lines(point(0., -3.)),
        modifiers: Modifiers::default(),
        touch_phase: TouchPhase::Started,
    });
    let (scroll, max) = editor.read_with(&cx, |e, _| (e.scroll.offset(), e.scroll.max()));
    assert!(scroll > 0.0, "向下滚轮应增加滚动位置");
    assert!(scroll <= max, "滚动位置不能超过上限");
}

/// 点击轨道空白处（滑块之外）应跳转到对应比例位置。
#[gpui::test]
async fn clicking_scrollbar_track_jumps(cx: &mut TestAppContext) {
    let text = (0..300).map(|i| format!("line {i}\n")).collect::<String>();
    let (mut cx, editor) = open(cx, &text).await;
    let bounds = editor
        .read_with(&cx, |e, _| e.element_bounds.get())
        .expect("首帧应写入布局边界");
    let x = bounds.origin.x + bounds.size.width - px(6.);
    let y = bounds.origin.y + bounds.size.height * 0.8;
    cx.simulate_click(point(x, y), Modifiers::default());
    let (scroll, max) = editor.read_with(&cx, |e, _| (e.scroll.offset(), e.scroll.max()));
    assert!(
        scroll > max * 0.5,
        "点击轨道下半部应跳到靠后的位置：{scroll}/{max}"
    );
    assert!(scroll <= max);
}

/// 内容不足一屏时不显示滚动条，拖动也不会滚动。
#[gpui::test]
async fn short_document_has_no_scrollbar(cx: &mut TestAppContext) {
    let (mut cx, editor) = open(cx, "只有两行\n第二行").await;
    let bounds = editor
        .read_with(&cx, |e, _| e.element_bounds.get())
        .expect("首帧应写入布局边界");
    let x = bounds.origin.x + bounds.size.width - px(6.);
    let y = bounds.origin.y + px(40.);
    cx.simulate_mouse_down(point(x, y), MouseButton::Left, Modifiers::default());
    cx.simulate_mouse_move(
        point(x, y + px(120.)),
        Some(MouseButton::Left),
        Modifiers::default(),
    );
    cx.simulate_mouse_up(
        point(x, y + px(120.)),
        MouseButton::Left,
        Modifiers::default(),
    );
    let (scroll, max) = editor.read_with(&cx, |e, _| (e.scroll.offset(), e.scroll.max()));
    assert_eq!(max, 0.0, "内容不足一屏时上限应为 0");
    assert_eq!(scroll, 0.0, "没有滚动条时拖动不应滚动");
}

/// 菜单命令入口与快捷键共用实现：查找会打开面板，撤销会回退编辑。
#[gpui::test]
async fn editor_commands_match_shortcut_behavior(cx: &mut TestAppContext) {
    use super::EditorCommand;
    let (mut cx, editor) = open(cx, "").await;
    cx.simulate_input("abc");
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            editor.run_command(EditorCommand::Undo, window, cx)
        });
    });
    assert_eq!(editor.read_with(&cx, |e, _| e.text()), "", "撤销应回退输入");

    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            editor.run_command(EditorCommand::Find, window, cx)
        });
    });
    assert!(
        editor.read_with(&cx, |e, _| e.search_state().0),
        "查找应打开面板"
    );
}
