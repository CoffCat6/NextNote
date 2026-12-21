//! 键盘链路端到端测试：在 headless 上下文里走真实的
//! `dispatch_keystroke → keymap / 输入处理器 → nn-engine` 路径。
//!
//! 这些测试存在的理由：M0 spike 的"窗口能画出来但敲键盘没反应"类故障，
//! 渲染正常时靠肉眼和日志都发现不了——必须用真实的按键派发来验证。

use gpui::{
    Modifiers, MouseButton, MouseDownEvent, TestAppContext, VisualTestContext, WindowAppearance,
    point, prelude::*, px,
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
async fn read_only_editor_ignores_text_input(cx: &mut TestAppContext) {
    let (mut cx, editor) = open(cx, "base").await;
    editor.update(&mut cx, |editor, cx| editor.set_read_only(true, cx));
    cx.simulate_input("xyz");
    cx.simulate_keystrokes("backspace");
    cx.simulate_keystrokes("enter");
    assert_eq!(
        editor.read_with(&cx, |e, _| e.text()),
        "base",
        "只读标签不应改变内容"
    );
    assert!(!editor.read_with(&cx, |e, _| e.is_dirty()));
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
async fn ctrl_backspace_deletes_previous_word(cx: &mut TestAppContext) {
    let (mut cx, editor) = open(cx, "hello world").await;
    cx.simulate_keystrokes("end");
    cx.simulate_keystrokes("secondary-backspace");
    assert_eq!(editor.read_with(&cx, |e, _| e.text()), "hello ");
    cx.simulate_keystrokes("secondary-backspace");
    assert_eq!(editor.read_with(&cx, |e, _| e.text()), "");
}

#[gpui::test]
async fn ctrl_delete_removes_next_word(cx: &mut TestAppContext) {
    let (mut cx, editor) = open(cx, "hello world").await;
    cx.simulate_keystrokes("secondary-delete");
    assert_eq!(editor.read_with(&cx, |e, _| e.text()), " world");
}

#[gpui::test]
async fn cut_whole_line_when_no_selection(cx: &mut TestAppContext) {
    let (mut cx, editor) = open(cx, "abc\ndef").await;
    // 光标在第 0 行行首、无选区 → 整行剪切（含换行）
    cx.simulate_keystrokes("secondary-x");
    assert_eq!(editor.read_with(&cx, |e, _| e.text()), "def");
}

#[gpui::test]
async fn cut_with_selection_deletes_only_selection(cx: &mut TestAppContext) {
    let (mut cx, editor) = open(cx, "abcdef").await;
    cx.simulate_keystrokes("shift-right shift-right");
    cx.simulate_keystrokes("secondary-x");
    assert_eq!(editor.read_with(&cx, |e, _| e.text()), "cdef");
}

#[gpui::test]
async fn delete_line_shortcut_removes_current_line(cx: &mut TestAppContext) {
    let (mut cx, editor) = open(cx, "a\nb\nc").await;
    cx.simulate_keystrokes("secondary-shift-k");
    assert_eq!(editor.read_with(&cx, |e, _| e.text()), "b\nc");
}

#[gpui::test]
async fn smart_home_toggles_between_indent_and_col0(cx: &mut TestAppContext) {
    let (mut cx, editor) = open(cx, "    hello").await;
    cx.simulate_keystrokes("end");
    cx.simulate_keystrokes("home");
    assert_eq!(editor.read_with(&cx, |e, _| e.cursor_offset()), 4);
    cx.simulate_keystrokes("home");
    assert_eq!(editor.read_with(&cx, |e, _| e.cursor_offset()), 0);
    cx.simulate_keystrokes("home");
    assert_eq!(editor.read_with(&cx, |e, _| e.cursor_offset()), 4);
}

#[gpui::test]
async fn snippet_prefix_tab_expands_with_placeholder(cx: &mut TestAppContext) {
    let (mut cx, editor) = open(cx, "").await;
    editor.update(&mut cx, |e, cx| {
        e.set_snippets(
            vec![("for".to_string(), "for ${1:i} in 0..n {}".to_string())],
            cx,
        )
    });
    cx.simulate_input("for");
    cx.simulate_keystrokes("tab");
    let text = editor.read_with(&cx, |e, _| e.text());
    assert_eq!(text, "for i in 0..n {}");
    let sel = editor.read_with(&cx, |e, _| e.sel.range());
    assert_eq!(&text[sel], "i", "首个占位符应被选中");
}

#[gpui::test]
async fn ctrl_space_completion_tab_accepts(cx: &mut TestAppContext) {
    let (mut cx, editor) = open(cx, "hello helper hel").await;
    cx.simulate_keystrokes("end");
    cx.simulate_keystrokes("secondary-space");
    assert!(
        editor.read_with(&cx, |e, _| e.completion.is_some()),
        "Ctrl+Space 应打开补全列表"
    );
    cx.simulate_keystrokes("tab");
    assert_eq!(editor.read_with(&cx, |e, _| e.text()), "hello helper hello");
}

#[gpui::test]
async fn line_diff_marks_are_set_and_cleared(cx: &mut TestAppContext) {
    let (mut cx, editor) = open(cx, "a\nb").await;
    editor.update(&mut cx, |e, cx| e.set_line_diff(vec![0, 1], cx));
    assert_eq!(
        editor.read_with(&cx, |e, _| e.line_diff.clone()),
        vec![0, 1]
    );
    editor.update(&mut cx, |e, cx| e.clear_line_diff(cx));
    assert!(editor.read_with(&cx, |e, _| e.line_diff.is_empty()));
}

#[gpui::test]
async fn typing_close_brace_dedents_whitespace_prefix(cx: &mut TestAppContext) {
    let (mut cx, editor) = open(cx, "    ").await;
    cx.simulate_keystrokes("end");
    cx.simulate_input("}");
    assert_eq!(editor.read_with(&cx, |e, _| e.text()), "}");
}

#[gpui::test]
async fn accept_ours_resolves_conflict_block(cx: &mut TestAppContext) {
    let (mut cx, editor) = open(cx, "<<<<<<< HEAD\nours\n=======\ntheirs\n>>>>>>> b\n").await;
    cx.simulate_keystrokes("secondary-alt-1");
    assert_eq!(editor.read_with(&cx, |e, _| e.text()), "ours\n");
}

#[gpui::test]
async fn accept_theirs_resolves_conflict_block(cx: &mut TestAppContext) {
    let (mut cx, editor) = open(cx, "<<<<<<< HEAD\nours\n=======\ntheirs\n>>>>>>> b\n").await;
    cx.simulate_keystrokes("secondary-alt-2");
    assert_eq!(editor.read_with(&cx, |e, _| e.text()), "theirs\n");
}

#[gpui::test]
async fn set_language_updates_meta(cx: &mut TestAppContext) {
    let (mut cx, editor) = open(cx, "fn main() {}").await;
    let before = editor.read_with(&cx, |e, _| e.meta().language.id);
    editor.update(&mut cx, |e, cx| e.set_language(nn_core::PLAIN, cx));
    let after = editor.read_with(&cx, |e, _| e.meta().language.id);
    assert_ne!(before, after);
    assert_eq!(after, nn_core::PLAIN.id);
}

#[gpui::test]
async fn typing_bracket_wraps_selection(cx: &mut TestAppContext) {
    let (mut cx, editor) = open(cx, "word").await;
    cx.simulate_keystrokes("secondary-a");
    cx.simulate_input("(");
    assert_eq!(editor.read_with(&cx, |e, _| e.text()), "(word)");
}

#[gpui::test]
async fn select_all_occurrences_selects_every_match(cx: &mut TestAppContext) {
    let (mut cx, editor) = open(cx, "foo bar foo baz foo").await;
    cx.simulate_keystrokes("secondary-shift-l");
    cx.simulate_input("x");
    assert_eq!(editor.read_with(&cx, |e, _| e.text()), "x bar x baz x");
}

#[gpui::test]
async fn multi_cursor_smart_pairs_each_cursor(cx: &mut TestAppContext) {
    let (mut cx, editor) = open(cx, " \n ").await;
    cx.simulate_keystrokes("secondary-alt-down");
    cx.simulate_input("(");
    assert_eq!(editor.read_with(&cx, |e, _| e.text()), "() \n() ");
}

#[gpui::test]
async fn status_snapshot_reflects_document(cx: &mut TestAppContext) {
    let (cx, editor) = open(cx, "hi\nthere").await;
    let snap = editor.read_with(&cx, |e, _| e.status_snapshot());
    assert_eq!(snap.line_count, 2);
    assert_eq!(snap.eol, "LF");
    assert_eq!(snap.encoding, "UTF-8");
    assert!(!snap.language.is_empty());
    assert_eq!(snap.bytes, "hi\nthere".len());
}

#[gpui::test]
async fn jump_to_matching_bracket_moves_to_partner(cx: &mut TestAppContext) {
    let (mut cx, editor) = open(cx, "(abc)").await;
    // 光标在 '(' → 跳到 ')'(offset 4)
    cx.simulate_keystrokes("secondary-shift-m");
    assert_eq!(editor.read_with(&cx, |e, _| e.cursor_offset()), 4);
    // 光标在 ')' → 跳回 '('(offset 0)
    cx.simulate_keystrokes("secondary-shift-m");
    assert_eq!(editor.read_with(&cx, |e, _| e.cursor_offset()), 0);
}

#[gpui::test]
async fn compact_editor_ignores_insert_line_shortcut(cx: &mut TestAppContext) {
    // 紧凑编辑器（工具箱 / Git 提交框）的 Ctrl+Enter 属于面板动作，
    // 不能触发编辑器的「向下插入行」；普通编辑器仍保持原行为。
    let (mut cx, editor) = open(cx, "one").await;
    editor.update(&mut cx, |e, cx| e.set_compact(true, cx));
    cx.update(|window, cx| {
        editor.read(cx).focus(window);
        let _ = window.draw(cx);
    });
    cx.simulate_keystrokes("secondary-enter");
    assert_eq!(editor.read_with(&cx, |e, _| e.text()), "one");

    editor.update(&mut cx, |e, cx| e.set_compact(false, cx));
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
    cx.simulate_keystrokes("secondary-enter");
    assert_eq!(
        editor.read_with(&cx, |e, _| e.text()),
        "one\n",
        "普通编辑器 Ctrl+Enter 仍向下插入行"
    );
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
async fn replace_all_preserves_case_when_enabled(cx: &mut TestAppContext) {
    let (mut cx, editor) = open_with_search(cx, "Cat dog cat", "cat").await;
    editor.update(&mut cx, |editor, cx| {
        editor.set_search_replacement("BIRD", cx);
        editor.search.preserve_case = true;
        editor.replace_all(cx)
    });
    // 全小写匹配 → 小写；首字母大写匹配 → 首字母大写（engine 的 apply_preserve_case）。
    assert_eq!(editor.read_with(&cx, |e, _| e.text()), "Bird dog bird");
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
    let (target, max) = editor.read_with(&cx, |e, _| (e.scroll_anim_target.get(), e.scroll.max()));
    // 平滑滚动：滚轮先设置动画目标，随后的帧插值逼近。
    let target = target.expect("滚轮应设置平滑滚动目标");
    assert!(target > 0.0, "向下滚轮的目标偏移应大于 0");
    assert!(target <= max, "滚动目标不能超过上限");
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

// ---------------------------------------------------------------------------
// 软换行：视觉行 ↔ 逻辑行映射、命中测试、滚动
// ---------------------------------------------------------------------------

#[test]
fn bracket_depths_track_nesting_per_line() {
    let doc = TextDocument::new("a {\n  b[\n    c\n  ]\n}\nd");
    let depths = super::compute_bracket_depths(&doc);
    assert_eq!(depths, vec![0, 1, 2, 2, 1, 0]);
}

#[gpui::test]
async fn bracket_depths_are_incremental_and_refresh_after_edit(cx: &mut TestAppContext) {
    // 深度表按行前缀缓存：逐行查询与一次性全量计算一致；
    // 在上方插入括号后，受影响行及之后的行深度要重算，不能沿用旧值。
    let (mut cx, editor) = open(cx, "a {\n  b\n  c\n}\n").await;
    let all = |cx: &VisualTestContext, editor: &gpui::Entity<CodeEditor>| {
        let count = editor.read_with(cx, |e, _| e.doc.line_count());
        (0..count)
            .map(|line| editor.read_with(cx, |e, _| e.bracket_depth_at_line(line)))
            .collect::<Vec<_>>()
    };
    // 顺序逐行查询（缓存只算到目标行，逐行推进）：
    // 行 0 "a {" 起点 0，行 1/2 起点 1，行 3 "}" 起点 1，行 4（末尾空行）起点 0。
    assert_eq!(all(&cx, &editor), vec![0, 1, 1, 1, 0]);
    // 与全量计算交叉校验：增量结果必须和整篇扫描一致。
    let full = editor.read_with(&cx, |e, _| super::compute_bracket_depths(&e.doc));
    assert_eq!(full, vec![0, 1, 1, 1, 0]);

    // 第 1 行行尾插入 "[" 后删掉智能配对补出的 "]"，留下未配对的 "["：
    // 第 2 行起的行首深度应全部 +1（缓存被截断重算，不能沿用旧深度表）。
    cx.simulate_keystrokes("down end");
    cx.simulate_input("[");
    cx.simulate_keystrokes("delete");
    let text = editor.read_with(&cx, |e, _| e.text());
    assert_eq!(text, "a {\n  b[\n  c\n}\n", "留下未配对的 [");
    assert_eq!(all(&cx, &editor), vec![0, 1, 2, 2, 1]);

    // 撤销一步：恢复智能配对补出的 "]"（"[" 与 "]" 配对，深度回到原值）。
    cx.simulate_keystrokes("secondary-z");
    assert_eq!(
        editor.read_with(&cx, |e, _| e.text()),
        "a {\n  b[]\n  c\n}\n"
    );
    assert_eq!(all(&cx, &editor), vec![0, 1, 1, 1, 0]);
}

fn wrap_prefs() -> super::EditorPrefs {
    super::EditorPrefs {
        word_wrap: true,
        ..Default::default()
    }
}

fn enable_wrap(cx: &mut VisualTestContext, editor: &gpui::Entity<CodeEditor>) {
    editor.update(cx, |editor, cx| editor.set_prefs(wrap_prefs(), cx));
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
}

/// 光标闪烁开关：关闭后取消定时器并让光标常亮，重新开启恢复定时器。
#[gpui::test]
async fn cursor_blink_setting_controls_task(cx: &mut TestAppContext) {
    let (mut cx, editor) = open(cx, "x").await;
    let running = editor.read_with(&cx, |e, _| e.blink_task.is_some());
    assert!(running, "默认应启动闪烁定时器");

    editor.update(&mut cx, |e, cx| e.set_cursor_blink(false, cx));
    let (running, visible) = editor.read_with(&cx, |e, _| {
        (e.blink_task.is_some(), e.cursor_blink_on.get())
    });
    assert!(!running, "关闭闪烁应取消定时器");
    assert!(visible, "关闭闪烁时光标应常亮");

    editor.update(&mut cx, |e, cx| e.set_cursor_blink(true, cx));
    let running = editor.read_with(&cx, |e, _| e.blink_task.is_some());
    assert!(running, "重新开启应恢复定时器");
}

/// 状态栏快照：字符数 / 词数 / 选区字符数。
#[gpui::test]
async fn status_snapshot_counts_chars_words_and_selection(cx: &mut TestAppContext) {
    let (mut cx, editor) = open(cx, "hello world\nsecond").await;
    let snap = editor.read_with(&cx, |e, _| e.status_snapshot());
    assert_eq!(snap.chars, "hello world\nsecond".chars().count());
    assert_eq!(snap.words, 3);
    assert_eq!(snap.selection_chars, 0);

    editor.update(&mut cx, |e, cx| e.set_selection_range(0..5, cx));
    let snap = editor.read_with(&cx, |e, _| e.status_snapshot());
    assert_eq!(snap.selection_chars, 5);
}

/// 合并行：Ctrl+J 键位 → 动作 → 处理器 全链路。
#[gpui::test]
async fn join_lines_keybinding_merges_lines(cx: &mut TestAppContext) {
    let (mut cx, editor) = open(cx, "foo\nbar").await;
    editor.update(&mut cx, |e, cx| e.set_cursor_for_test(0, cx));
    cx.simulate_keystrokes("secondary-j");
    let text = editor.read_with(&cx, |e, _| e.text());
    assert_eq!(text, "foo bar");
}

/// 一条超长逻辑行折成多视觉行；点击第二视觉行，光标仍在该逻辑行更靠后的位置。
#[gpui::test]
async fn soft_wrap_maps_visual_rows_to_offsets(cx: &mut TestAppContext) {
    let text = "0123456789".repeat(30);
    let (mut cx, editor) = open(cx, &text).await;
    enable_wrap(&mut cx, &editor);
    let (bounds, total_rows, line_count) = editor.read_with(&cx, |e, _| {
        (
            e.element_bounds.get().expect("首帧边界"),
            e.wrap.total_rows(e.doc.line_count()),
            e.doc.line_count(),
        )
    });
    assert_eq!(line_count, 1, "没有换行符 → 一个逻辑行");
    assert!(total_rows > 1, "长行应折成多个视觉行：{total_rows}");

    let line_height = editor.read_with(&cx, |e, _| e.line_height);
    let position = point(
        bounds.origin.x + px(20.),
        bounds.origin.y + px(1.5 * line_height),
    );
    cx.simulate_click(position, Modifiers::default());
    let (line, col, offset) = editor.read_with(&cx, |e, _| {
        let (line, col) = e.line_col();
        (line, col, e.cursor_offset())
    });
    assert_eq!(line, 1, "仍在第一个逻辑行");
    assert!(
        col > 1,
        "应落在第二视觉行靠后的列：col={col} offset={offset}"
    );
}

/// 逻辑行 → 视觉行前缀：设置首个可见行后，读回仍是同一逻辑行。
#[gpui::test]
async fn soft_wrap_scroll_line_roundtrips(cx: &mut TestAppContext) {
    let long = "long-line-content-".repeat(40);
    let text = (0..40).map(|_| long.clone()).collect::<Vec<_>>().join("\n");
    let (mut cx, editor) = open(cx, &text).await;
    enable_wrap(&mut cx, &editor);
    let start_of_line_2 = editor.read_with(&cx, |e, _| e.wrap.line_start_row(2));
    assert!(start_of_line_2 > 2, "前两行已折行：{start_of_line_2}");
    assert!(editor.read_with(&cx, |e, _| e.wrap.line_start_row(2)) > 2);
    editor.update(&mut cx, |e, cx| e.set_scroll_line(2, cx));
    assert_eq!(editor.read_with(&cx, |e, _| e.scroll_line()), 2);
}

/// 光标在折行后的靠后视觉行时，ensure 会按视觉行滚动，而不是按逻辑行。
#[gpui::test]
async fn soft_wrap_cursor_visibility_uses_visual_row(cx: &mut TestAppContext) {
    let long = "very-long-line-".repeat(30);
    let text = (0..20).map(|_| long.clone()).collect::<Vec<_>>().join("\n");
    let (mut cx, editor) = open(cx, &text).await;
    enable_wrap(&mut cx, &editor);
    let end = editor.read_with(&cx, |e, _| e.doc.len_bytes());
    editor.update(&mut cx, |e, cx| {
        e.set_cursor_for_test(end, cx);
        e.ensure_cursor_visible();
    });
    let scroll = editor.read_with(&cx, |e, _| e.scroll.offset());
    assert!(scroll > 0.0, "光标在文档末尾时应滚动到下方：{scroll}");
    // 末尾可见：滚动位置不超过内容高度 - 视口
    let max = editor.read_with(&cx, |e, _| e.scroll.max());
    assert!(scroll <= max);
}

/// 软换行的行内几何：行首偏移归下一行、x 归零、点命中落在对应视觉行。
#[gpui::test]
async fn soft_wrap_line_geometry_helpers(cx: &mut TestAppContext) {
    let text = "hello world hello world";
    let (mut cx, _editor) = open(cx, "").await;
    let (layout, wrapped_len) = cx.update(|window, _| {
        let run = gpui::TextRun {
            len: text.len(),
            font: gpui::font("DejaVu Sans Mono"),
            color: gpui::black(),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let wrapped = window
            .text_system()
            .shape_text(
                text.to_string().into(),
                px(14.),
                &[run],
                Some(px(60.)),
                None,
            )
            .unwrap()
            .first()
            .cloned()
            .unwrap();
        let len = wrapped.len();
        (
            super::LineLayout::new(
                0,
                0,
                len,
                text.to_string(),
                point(px(0.), px(0.)),
                wrapped,
                0.0,
                0,
            ),
            len,
        )
    });
    assert!(
        layout.row_count() >= 3,
        "应折成多行：{}",
        layout.row_count()
    );
    assert_eq!(wrapped_len, text.len());
    for row in 1..layout.row_count() {
        let start = layout.rows[row].start;
        assert_eq!(layout.row_for_offset(start), row, "行首偏移应归下一视觉行");
        assert_eq!(
            layout.x_for_offset(start, row, 14.),
            px(0.),
            "行首 x 必须归零（不能沿用上一行末尾）"
        );
        assert!(
            f32::from(layout.row_width(row, 14.)) > 0.0,
            "非空视觉行宽度为正"
        );
    }
    let index = layout.index_for_point(px(10.), 1, 14.);
    assert!(
        index >= layout.rows[1].start,
        "第二行点击应落在第二行的范围：index={index} ranges={:?}",
        layout.rows
    );
}

/// 软换行下 IME 候选框跟随**正确的视觉行**（而不是逻辑行首）。
#[gpui::test]
async fn soft_wrap_ime_bounds_follow_visual_row(cx: &mut TestAppContext) {
    use gpui::EntityInputHandler;
    let text = "0123456789".repeat(30);
    let (mut cx, editor) = open(cx, &text).await;
    enable_wrap(&mut cx, &editor);
    let (row1_start, line_top, line_height, element_bounds) = editor.read_with(&cx, |e, _| {
        let layout = e.layout.borrow().clone().expect("首帧布局");
        let entry = layout.first().expect("第一行").clone();
        (
            entry.rows[1].start,
            entry.origin.y,
            e.line_height,
            e.element_bounds.get().expect("边界"),
        )
    });
    let offset = row1_start.max(1);
    let bounds = cx
        .update(|window, cx| {
            editor.update(cx, |editor, cx| {
                editor.bounds_for_range(offset..offset + 1, element_bounds, window, cx)
            })
        })
        .expect("第二视觉行应有候选框位置");
    let expected_min = f32::from(line_top) + line_height * 0.9;
    assert!(
        f32::from(bounds.origin.y) >= expected_min,
        "候选框应落在第二视觉行：y={} expected >={expected_min}",
        f32::from(bounds.origin.y)
    );
}

/// 软换行布局尚未测量时设置首行：布局就绪后必须按视觉行应用。
#[gpui::test]
async fn soft_wrap_pending_scroll_applies_after_measure(cx: &mut TestAppContext) {
    let long = "pending-scroll-line-".repeat(30);
    let text = (0..40).map(|_| long.clone()).collect::<Vec<_>>().join("\n");
    let (mut cx, editor) = open(cx, &text).await;
    // 同一帧内打开换行并设置首行：wrap 尚未测量 → 必须走 pending 分支
    editor.update(&mut cx, |e, cx| {
        e.set_prefs(wrap_prefs(), cx);
        e.set_scroll_line(10, cx);
    });
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
    let (scroll_line, pending) =
        editor.read_with(&cx, |e, _| (e.scroll_line(), e.pending_scroll_line));
    assert_eq!(scroll_line, 10, "布局就绪后应按视觉行应用首行");
    assert!(pending.is_none(), "应用后应清空 pending");
}

/// 单条编辑只重排受影响的行：第一行变长后行高表更新，第二行保持 1 行。
#[gpui::test]
async fn soft_wrap_single_edit_reflows_only_affected_line(cx: &mut TestAppContext) {
    use nn_engine::commands;
    let text = format!("{}\nshort second line", "x".repeat(90));
    let (mut cx, editor) = open(cx, &text).await;
    enable_wrap(&mut cx, &editor);
    let before = editor.read_with(&cx, |e, _| e.wrap.rows_in_line(0));
    editor.update(&mut cx, |e, cx| {
        let end = e.doc.line_end(0);
        e.set_cursor_for_test(end, cx);
        e.edit(cx, |doc, sel, history| {
            commands::insert_text(
                doc,
                sel,
                history,
                &"y".repeat(200),
                std::time::Instant::now(),
            );
        });
    });
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
    let (first, second) =
        editor.read_with(&cx, |e, _| (e.wrap.rows_in_line(0), e.wrap.rows_in_line(1)));
    assert!(
        first > before,
        "第一行应变长：before={before} after={first}"
    );
    assert_eq!(second, 1, "未受影响的行不应重新测量错位");
}

/// 首次打开查找面板：焦点必须落到查询框（Enter 走“下一个匹配”，不能编辑文档）。
#[gpui::test]
async fn first_open_search_focuses_query_input(cx: &mut TestAppContext) {
    let text = "alpha beta alpha";
    let (mut cx, editor) = open(cx, text).await;
    cx.simulate_keystrokes("secondary-f");
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            editor.set_search_query("alpha", cx);
        });
        let _ = window.draw(cx);
    });
    let before = editor.read_with(&cx, |e, _| e.selection());
    cx.simulate_keystrokes("enter");
    let (after, doc) = editor.read_with(&cx, |e, _| (e.selection(), e.text()));
    assert_ne!(before, after, "Enter 应跳到下一个匹配");
    assert_eq!(doc, text, "Enter 不应编辑文档");
}

// ---------------------------------------------------------------------------
// 代码折叠
// ---------------------------------------------------------------------------

/// 折叠隐藏正文、起始行仍可见；展开恢复。
#[gpui::test]
async fn folding_hides_body_and_unfold_restores(cx: &mut TestAppContext) {
    let text = "root:\n  a\n  b\nafter\n";
    let (mut cx, editor) = open(cx, text).await;
    let line_count = editor.read_with(&cx, |e, _| e.doc.line_count());
    assert_eq!(editor.read_with(&cx, |e, _| e.fold_state()), (0, 0));

    cx.simulate_keystrokes("secondary-shift-bracketleft");
    let dbg = editor.read_with(&cx, |e, _| {
        (
            e.fold_state(),
            e.wrap.is_hidden(1),
            e.wrap.total_rows(line_count),
            line_count,
        )
    });
    println!("DBG fold {dbg:?}");
    assert_eq!(editor.read_with(&cx, |e, _| e.fold_state()), (1, 2));
    assert_eq!(
        editor.read_with(&cx, |e, _| e.wrap.total_rows(line_count)),
        3,
        "只剩起始行、尾行与末尾空行"
    );
    assert_eq!(
        editor.read_with(&cx, |e, _| e.text()),
        text,
        "折叠不改变文本"
    );

    cx.simulate_keystrokes("secondary-shift-bracketright");
    assert_eq!(editor.read_with(&cx, |e, _| e.fold_state()), (0, 0));
    assert_eq!(
        editor.read_with(&cx, |e, _| e.wrap.total_rows(line_count)),
        5
    );
}

/// 点击 gutter 的折叠标记切换折叠，且不移动光标。
#[gpui::test]
async fn clicking_fold_marker_toggles(cx: &mut TestAppContext) {
    let text = "root:\n  a\n  b\nafter\n";
    let (mut cx, editor) = open(cx, text).await;
    let (bounds, line_height) = editor.read_with(&cx, |e, _| {
        (e.element_bounds.get().expect("首帧边界"), e.line_height)
    });
    let position = point(
        bounds.origin.x + px(5.),
        bounds.origin.y + px(line_height * 0.5),
    );
    cx.simulate_click(position, Modifiers::default());
    assert_eq!(editor.read_with(&cx, |e, _| e.fold_state()), (1, 2));
    assert_eq!(
        editor.read_with(&cx, |e, _| e.cursor_offset()),
        0,
        "点折叠标记不应移动光标"
    );
    cx.simulate_click(position, Modifiers::default());
    assert_eq!(editor.read_with(&cx, |e, _| e.fold_state()), (0, 0));
}

/// 光标移动进折叠区时自动展开，避免光标不可见。
#[gpui::test]
async fn moving_cursor_into_fold_unfolds(cx: &mut TestAppContext) {
    let text = "root:\n  a\n  b\nafter\n";
    let (mut cx, editor) = open(cx, text).await;
    cx.simulate_keystrokes("secondary-shift-bracketleft");
    assert_eq!(editor.read_with(&cx, |e, _| e.fold_state()), (1, 2));
    let hidden_offset = editor.read_with(&cx, |e, _| e.doc.line_start(1));
    editor.update(&mut cx, |editor, cx| {
        editor.set_cursor_for_test(hidden_offset, cx);
        editor.after_move(cx);
    });
    assert_eq!(
        editor.read_with(&cx, |e, _| e.fold_state()),
        (0, 0),
        "光标进入折叠区应自动展开"
    );
}

/// `Ctrl+/` 切换行注释：整行注释 / 取消，缩进保留。
#[gpui::test]
async fn toggle_comment_shortcut_roundtrips(cx: &mut TestAppContext) {
    let (mut cx, editor) = open(cx, "let a = 1;\n  let b = 2;").await;
    cx.simulate_keystrokes("secondary-a");
    cx.simulate_keystrokes("secondary-/");
    assert_eq!(
        editor.read_with(&cx, |e, _| e.text()),
        "// let a = 1;\n  // let b = 2;"
    );
    cx.simulate_keystrokes("secondary-/");
    assert_eq!(
        editor.read_with(&cx, |e, _| e.text()),
        "let a = 1;\n  let b = 2;"
    );
}

/// 换行符切换只改保存序列化，不改内存 LF 文本，并标记脏。
#[gpui::test]
async fn set_eol_marks_dirty_and_serializes(cx: &mut TestAppContext) {
    let (mut cx, editor) = open(cx, "a\nb").await;
    editor.update(&mut cx, |editor, cx| editor.set_eol(LineEnding::Crlf, cx));
    assert_eq!(editor.read_with(&cx, |e, _| e.eol()), LineEnding::Crlf);
    assert_eq!(editor.read_with(&cx, |e, _| e.text()), "a\nb");
    assert!(editor.read_with(&cx, |e, _| e.is_dirty()));
    let bytes = editor.read_with(&cx, |e, _| e.bytes_for_save());
    assert_eq!(bytes, b"a\r\nb");
}

/// 右键定位：点在选区内保留选区，点在选区外塌缩到点击处。
#[gpui::test]
async fn context_menu_right_click_keeps_or_moves_selection(cx: &mut TestAppContext) {
    let (mut cx, editor) = open(cx, "hello world\nsecond line").await;
    let moved = editor.update(&mut cx, |editor, cx| {
        editor.prepare_context_menu(point(px(60.), px(10.)), cx)
    });
    assert!(moved, "点击应在编辑区内");
    assert!(!editor.read_with(&cx, |e, _| e.has_selection()));
    cx.simulate_keystrokes("secondary-a");
    let kept = editor.update(&mut cx, |editor, cx| {
        editor.prepare_context_menu(point(px(60.), px(10.)), cx)
    });
    assert!(kept);
    assert!(
        editor.read_with(&cx, |e, _| e.has_selection()),
        "点在选区内应保留选区"
    );
}

/// 多光标：Ctrl+Alt+↓ 加光标后输入落到所有光标，Esc 收起。
#[gpui::test]
async fn multi_cursor_typing_and_escape(cx: &mut TestAppContext) {
    let (mut cx, editor) = open(cx, "aa\nbb\ncc").await;
    // 光标到 0 行行首
    cx.simulate_keystrokes("secondary-alt-down");
    cx.simulate_keystrokes("secondary-alt-down");
    let count = editor.read_with(&cx, |e, _| e.extra_cursor_count());
    assert_eq!(count, 2, "两次 Ctrl+Alt+↓ 应有两个附加光标");
    cx.simulate_input("X");
    assert_eq!(
        editor.read_with(&cx, |e, _| e.text()),
        "Xaa\nXbb\nXcc",
        "输入应同时落到三个光标"
    );
    // Esc 收起附加光标，后续输入只到主光标
    cx.simulate_keystrokes("escape");
    assert_eq!(editor.read_with(&cx, |e, _| e.extra_cursor_count()), 0);
    cx.simulate_input("Y");
    let text = editor.read_with(&cx, |e, _| e.text());
    assert_eq!(text.chars().filter(|c| *c == 'Y').count(), 1, "单光标输入");
}

/// 多光标退格：三个行首都删一个字符。
#[gpui::test]
async fn multi_cursor_backspace_and_undo(cx: &mut TestAppContext) {
    let (mut cx, editor) = open(cx, "1234\n5678\n90ab").await;
    cx.simulate_keystrokes("secondary-alt-down");
    cx.simulate_keystrokes("secondary-alt-down");
    cx.simulate_keystrokes("delete");
    assert_eq!(editor.read_with(&cx, |e, _| e.text()), "234\n678\n0ab");
    // 一次撤销应撤掉全部三处（同一事务）
    cx.simulate_keystrokes("secondary-z");
    assert_eq!(
        editor.read_with(&cx, |e, _| e.text()),
        "1234\n5678\n90ab",
        "一次 Ctrl+Z 撤掉全部多光标删除"
    );
    assert_eq!(editor.read_with(&cx, |e, _| e.extra_cursor_count()), 0);
}

/// 多光标移动：方向键同步移动所有光标。
#[gpui::test]
async fn multi_cursor_movement(cx: &mut TestAppContext) {
    let (mut cx, editor) = open(cx, "aa\nbb").await;
    cx.simulate_keystrokes("end secondary-alt-up");
    // end 移到行尾（第 1 行？初始光标 0 行行首）——重建：光标 0，end -> 2
    cx.simulate_keystrokes("secondary-alt-down");
    let count = editor.read_with(&cx, |e, _| e.extra_cursor_count());
    assert!(count >= 1);
    cx.simulate_keystrokes("left");
    let text = editor.read_with(&cx, |e, _| e.text());
    assert_eq!(text, "aa\nbb", "移动不改文本");
    // 所有光标都应左移且仍存在
    assert!(editor.read_with(&cx, |e, _| e.extra_cursor_count()) >= 1);
}

// ---------------------------------------------------------------------------
// 鼠标选择 / 基础导航 / 多选相同词 / 文本变换 / 选区内查找
// ---------------------------------------------------------------------------

/// 双击选词、三击选行；多击不会退化成单点选择。
#[gpui::test]
async fn double_and_triple_click_select_word_and_line(cx: &mut TestAppContext) {
    let (mut cx, editor) = open(cx, "alpha beta\nsecond line").await;
    let (bounds, gutter, line_height) = editor.read_with(&cx, |e, _| {
        (
            e.element_bounds.get().expect("首帧边界"),
            e.gutter_width.get(),
            e.line_height,
        )
    });
    let position = point(
        bounds.origin.x + px(gutter) + px(2.),
        bounds.origin.y + px(line_height * 0.5),
    );

    let click = |count| MouseDownEvent {
        position,
        button: MouseButton::Left,
        modifiers: Modifiers::default(),
        click_count: count,
        first_mouse: false,
    };
    cx.simulate_event(click(2));
    assert_eq!(
        editor.read_with(&cx, |e, _| e.selection()),
        0..5,
        "双击应选中 alpha"
    );
    cx.simulate_event(click(3));
    assert_eq!(
        editor.read_with(&cx, |e, _| e.selection()),
        0..11,
        "三击应选中整行（含换行）"
    );
}

/// 拖拽选择到视口下方时自动滚动。
#[gpui::test]
async fn dragging_below_viewport_autoscrolls(cx: &mut TestAppContext) {
    let text = (0..300).map(|i| format!("line {i}\n")).collect::<String>();
    let (mut cx, editor) = open(cx, &text).await;
    let bounds = editor
        .read_with(&cx, |e, _| e.element_bounds.get())
        .expect("首帧边界");
    let x = bounds.origin.x + px(80.);
    cx.simulate_mouse_down(
        point(x, bounds.origin.y + px(10.)),
        MouseButton::Left,
        Modifiers::default(),
    );
    cx.simulate_mouse_move(
        point(x, bounds.origin.y + bounds.size.height - px(2.)),
        Some(MouseButton::Left),
        Modifiers::default(),
    );
    let scroll = editor.read_with(&cx, |e, _| e.scroll.offset());
    assert!(scroll > 0.0, "拖到视口下方应自动滚动：scroll={scroll}");
    cx.simulate_mouse_up(
        point(x, bounds.origin.y + bounds.size.height - px(2.)),
        MouseButton::Left,
        Modifiers::default(),
    );
    assert!(
        !editor.read_with(&cx, |e, _| e.is_dragging.get()),
        "松开鼠标后应结束拖拽"
    );
}

/// PageUp / PageDown 按视口行数移动；Ctrl+Home/End 到文档边界。
#[gpui::test]
async fn page_and_document_navigation(cx: &mut TestAppContext) {
    let text = (0..80).map(|i| format!("line {i}\n")).collect::<String>();
    let (mut cx, editor) = open(cx, &text).await;
    let page = editor.read_with(&cx, |e, _| e.page_lines());

    cx.simulate_keystrokes("pagedown");
    assert_eq!(
        editor.read_with(&cx, |e, _| e.doc.line_of(e.sel.head)),
        page,
        "PageDown 应下移一页"
    );
    cx.simulate_keystrokes("pageup");
    assert_eq!(
        editor.read_with(&cx, |e, _| e.doc.line_of(e.sel.head)),
        0,
        "PageUp 应回到首行"
    );

    cx.simulate_keystrokes("pagedown pagedown");
    cx.simulate_keystrokes("secondary-home");
    assert_eq!(editor.read_with(&cx, |e, _| e.cursor_offset()), 0);
    let len = editor.read_with(&cx, |e, _| e.doc_len());
    cx.simulate_keystrokes("secondary-end");
    assert_eq!(editor.read_with(&cx, |e, _| e.cursor_offset()), len);
}

/// Ctrl+L 选中整行。
#[gpui::test]
async fn ctrl_l_selects_line(cx: &mut TestAppContext) {
    let (mut cx, editor) = open(cx, "aa\nbb").await;
    cx.simulate_keystrokes("secondary-l");
    assert_eq!(editor.read_with(&cx, |e, _| e.selection()), 0..3);
}

/// Ctrl+D：先选词，再加下一个相同词；输入同时替换所有选区。
#[gpui::test]
async fn ctrl_d_selects_next_occurrence_and_edits_all(cx: &mut TestAppContext) {
    let (mut cx, editor) = open(cx, "foo bar foo baz foo").await;
    cx.simulate_keystrokes("secondary-d");
    assert_eq!(editor.read_with(&cx, |e, _| e.selection()), 0..3);
    assert_eq!(editor.read_with(&cx, |e, _| e.extra_cursor_count()), 0);

    cx.simulate_keystrokes("secondary-d");
    let second = 8..11;
    assert_eq!(editor.read_with(&cx, |e, _| e.selection()), second);
    assert_eq!(editor.read_with(&cx, |e, _| e.extra_cursor_count()), 1);

    cx.simulate_input("X");
    assert_eq!(
        editor.read_with(&cx, |e, _| e.text()),
        "X bar X baz foo",
        "两个选区应同时被替换"
    );
    // 同一事务：一次撤销全部还原
    cx.simulate_keystrokes("secondary-z");
    assert_eq!(
        editor.read_with(&cx, |e, _| e.text()),
        "foo bar foo baz foo"
    );
}

/// 文本变换命令走与菜单相同的动作派发链路。
#[gpui::test]
async fn text_transform_actions_edit_selection(cx: &mut TestAppContext) {
    let (mut cx, editor) = open(cx, "b\na\nc  ").await;
    cx.simulate_keystrokes("secondary-a");
    cx.update(|window, cx| {
        window.dispatch_action(Box::new(super::SortLines), cx);
    });
    assert_eq!(editor.read_with(&cx, |e, _| e.text()), "a\nb\nc  ");

    // 选区在排序后仍覆盖整个块；再修剪行尾空白
    cx.simulate_keystrokes("secondary-a");
    cx.update(|window, cx| {
        window.dispatch_action(Box::new(super::TrimTrailingWhitespace), cx);
    });
    assert_eq!(editor.read_with(&cx, |e, _| e.text()), "a\nb\nc");
}

/// Tab → 空格（默认宽度 4）与大小写命令。
#[gpui::test]
async fn tabs_to_spaces_and_case_actions(cx: &mut TestAppContext) {
    let (mut cx, editor) = open(cx, "\tX").await;
    cx.simulate_keystrokes("secondary-a");
    cx.update(|window, cx| {
        window.dispatch_action(Box::new(super::TabsToSpaces), cx);
    });
    assert_eq!(editor.read_with(&cx, |e, _| e.text()), "    X");

    cx.simulate_keystrokes("secondary-a");
    cx.update(|window, cx| {
        window.dispatch_action(Box::new(super::TransformLower), cx);
    });
    assert_eq!(editor.read_with(&cx, |e, _| e.text()), "    x");
}

/// 选区内查找：作用域取打开面板时的选区，选中匹配不会缩小作用域。
#[gpui::test]
async fn find_in_selection_limits_matches(cx: &mut TestAppContext) {
    let (mut cx, editor) = open(cx, "foo bar foo baz foo").await;
    editor.update(&mut cx, |editor, cx| {
        editor.set_selection_range(0..7, cx);
        editor.open_search(cx);
        editor.set_search_query("foo", cx);
    });
    assert_eq!(editor.read_with(&cx, |e, _| e.search.matches.len()), 3);

    editor.update(&mut cx, |editor, cx| {
        editor.toggle_search_in_selection(cx);
    });
    assert!(editor.read_with(&cx, |e, _| e.search.in_selection));
    assert_eq!(
        editor.read_with(&cx, |e, _| e.search.matches.clone()),
        vec![0..3],
        "只应命中选区内的 foo"
    );

    editor.update(&mut cx, |editor, cx| {
        editor.toggle_search_in_selection(cx);
    });
    assert_eq!(editor.read_with(&cx, |e, _| e.search.matches.len()), 3);
}

// ---------------------------------------------------------------------------
// 鼠标多光标 / 列选择
// ---------------------------------------------------------------------------

fn text_origin(
    editor: &gpui::Entity<CodeEditor>,
    cx: &VisualTestContext,
) -> (gpui::Point<gpui::Pixels>, f32) {
    editor.read_with(cx, |e, _| {
        let bounds = e.element_bounds.get().expect("首帧边界");
        (
            point(bounds.origin.x + px(e.gutter_width.get()), bounds.origin.y),
            e.line_height,
        )
    })
}

/// Alt+单击在点击处加光标，主光标保持不动。
#[gpui::test]
async fn alt_click_adds_cursor(cx: &mut TestAppContext) {
    let (mut cx, editor) = open(cx, "abcd\nefgh\nijkl").await;
    let (origin, line_height) = text_origin(&editor, &cx);
    let position = point(origin.x + px(2.), origin.y + px(line_height * 1.5));
    let alt = Modifiers {
        alt: true,
        ..Default::default()
    };
    cx.simulate_mouse_down(position, MouseButton::Left, alt);
    cx.simulate_mouse_up(position, MouseButton::Left, alt);

    assert_eq!(editor.read_with(&cx, |e, _| e.cursor_offset()), 0);
    assert_eq!(editor.read_with(&cx, |e, _| e.extra_cursor_count()), 1);
    assert_eq!(
        editor.read_with(&cx, |e, _| e.extra_cursors[0].head),
        5,
        "附加光标应落在第二行行首"
    );

    cx.simulate_input("X");
    assert_eq!(editor.read_with(&cx, |e, _| e.text()), "Xabcd\nXefgh\nijkl");
    cx.simulate_keystrokes("secondary-z");
    assert_eq!(editor.read_with(&cx, |e, _| e.text()), "abcd\nefgh\nijkl");
}

/// Alt+纵向拖拽形成多行同列光标；输入同时作用到每一行。
#[gpui::test]
async fn alt_drag_creates_column_cursors(cx: &mut TestAppContext) {
    let (mut cx, editor) = open(cx, "abcd\nefgh\nijkl").await;
    let (origin, line_height) = text_origin(&editor, &cx);
    let x = origin.x + px(2.);
    let start = point(x, origin.y + px(line_height * 0.5));
    let end = point(x, origin.y + px(line_height * 2.5));
    let alt = Modifiers {
        alt: true,
        ..Default::default()
    };
    cx.simulate_mouse_down(start, MouseButton::Left, alt);
    cx.simulate_mouse_move(end, Some(MouseButton::Left), alt);
    cx.simulate_mouse_up(end, MouseButton::Left, alt);

    assert_eq!(editor.read_with(&cx, |e, _| e.extra_cursor_count()), 2);
    let mut offsets: Vec<usize> = editor.read_with(&cx, |e, _| {
        e.all_cursors()
            .into_iter()
            .map(|cursor| cursor.head)
            .collect()
    });
    offsets.sort_unstable();
    assert_eq!(offsets, vec![0, 5, 10], "三行行首各一个光标");

    cx.simulate_input("X");
    assert_eq!(
        editor.read_with(&cx, |e, _| e.text()),
        "Xabcd\nXefgh\nXijkl"
    );
}

/// 悬挂缩进：续行（第 2 视觉行起）的 x 起点整体右移 `continuation_indent`，
/// 命中测试相应扣除缩进（点击缩进区仍归行首）。
#[gpui::test]
async fn hanging_indent_shifts_continuation_rows(cx: &mut TestAppContext) {
    let text = "hello world hello world";
    let indent = 32.0f32;
    let (mut cx, _editor) = open(cx, "").await;
    let layout = cx.update(|window, _| {
        let run = gpui::TextRun {
            len: text.len(),
            font: gpui::font("DejaVu Sans Mono"),
            color: gpui::black(),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let wrapped = window
            .text_system()
            .shape_text(
                text.to_string().into(),
                px(14.),
                &[run],
                Some(px(60.)),
                None,
            )
            .unwrap()
            .first()
            .cloned()
            .unwrap();
        let len = wrapped.len();
        super::LineLayout::new(
            0,
            0,
            len,
            text.to_string(),
            point(px(0.), px(0.)),
            wrapped,
            indent,
            0,
        )
    });
    assert!(layout.row_count() >= 2, "应折成多行");
    // 第一行不缩进；续行行首 x == 缩进
    assert_eq!(layout.x_for_offset(0, 0, 14.), px(0.));
    for row in 1..layout.row_count() {
        let start = layout.rows[row].start;
        assert_eq!(
            layout.x_for_offset(start, row, 14.),
            px(indent),
            "续行行首应右移缩进"
        );
        assert!(
            f32::from(layout.row_width(row, 14.)) > indent,
            "续行右边界在缩进之后"
        );
        // 点击续行缩进区（x < indent）映射回该行行首
        assert_eq!(
            layout.index_for_point(px(indent), row, 14.),
            start,
            "点击续行左侧缩进应归该行行首"
        );
    }
}

/// 连字 / 字体回退偏好在 `editor_font()` 上生效。
#[gpui::test]
async fn editor_font_applies_ligature_and_fallback_prefs(cx: &mut TestAppContext) {
    let (mut cx, editor) = open(cx, "abc").await;

    // 默认：连字开启（不写 calt=0）、无显式回退
    let default_font = editor.read_with(&cx, |e, _| e.editor_font());
    assert_eq!(default_font.features.is_calt_enabled(), None);
    assert!(default_font.fallbacks.is_none());

    // 关闭连字 + 设置回退链
    editor.update(&mut cx, |e, _| {
        e.prefs.font_ligatures = false;
        e.prefs.font_fallbacks = vec!["Noto Sans Mono CJK SC".into(), "DejaVu Sans Mono".into()];
    });
    let font = editor.read_with(&cx, |e, _| e.editor_font());
    assert_eq!(
        font.features.is_calt_enabled(),
        Some(false),
        "关闭连字应写入 calt=0"
    );
    let fallbacks = font
        .fallbacks
        .as_ref()
        .map(|f| f.fallback_list().to_vec())
        .unwrap_or_default();
    assert_eq!(fallbacks, vec!["Noto Sans Mono CJK SC", "DejaVu Sans Mono"]);
}

/// 打开文件检测到的缩进覆盖全局 Tab 设置，且改设置（set_prefs）后仍保留。
#[gpui::test]
async fn detected_indent_overrides_and_survives_set_prefs(cx: &mut TestAppContext) {
    let (mut cx, editor) = open(cx, "a\n\tb\n").await;
    editor.update(&mut cx, |e, cx| e.set_detected_indent(Some((2, true)), cx));
    assert_eq!(
        editor.read_with(&cx, |e, _| (e.prefs().tab_width, e.prefs().insert_spaces)),
        (2, true)
    );
    // 改变全局 prefs（如切换换行）后，检测到的缩进仍然生效
    editor.update(&mut cx, |e, cx| {
        e.set_prefs(
            super::EditorPrefs {
                tab_width: 8,
                insert_spaces: false,
                word_wrap: true,
                ..Default::default()
            },
            cx,
        )
    });
    assert_eq!(
        editor.read_with(&cx, |e, _| (e.prefs().tab_width, e.prefs().insert_spaces)),
        (2, true),
        "检测到的缩进应覆盖全局 Tab / 空格设置"
    );
}

/// 保存时的「修剪行尾空白」整篇执行且可重复无副作用。
#[gpui::test]
async fn trim_trailing_whitespace_all_trims_document(cx: &mut TestAppContext) {
    let (mut cx, editor) = open(cx, "a   \nb\t \n").await;
    let changed = editor.update(&mut cx, |e, cx| e.trim_trailing_whitespace_all(cx));
    assert!(changed, "应检测到行尾空白并修剪");
    assert_eq!(editor.read_with(&cx, |e, _| e.text()), "a\nb\n");
    // 已无行尾空白：再次修剪无变化
    let again = editor.update(&mut cx, |e, cx| e.trim_trailing_whitespace_all(cx));
    assert!(!again);
}

/// 悬挂缩进开启时，渲染层的实际折行行数必须与行高表一致（否则滚动 / 命中错位）。
#[gpui::test]
async fn hanging_indent_measurement_matches_rendered_rows(cx: &mut TestAppContext) {
    let text = format!("    {}", "0123456789".repeat(30));
    let (mut cx, editor) = open(cx, &text).await;
    editor.update(&mut cx, |e, cx| {
        e.set_prefs(
            super::EditorPrefs {
                word_wrap: true,
                wrap_hanging_indent: true,
                ..Default::default()
            },
            cx,
        );
    });
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
    let (total_rows, table_rows, rendered) = editor.read_with(&cx, |e, _| {
        let table_rows = e.wrap.rows_in_line(0) as usize;
        let rendered = e
            .layout
            .borrow()
            .as_ref()
            .and_then(|v| v.iter().find(|l| l.line == 0))
            .map(|l| (l.rows.len(), l.continuation_indent));
        (e.wrap.total_rows(e.doc.line_count()), table_rows, rendered)
    });
    assert!(total_rows > 1, "长缩进行应折成多行：{total_rows}");
    let (rendered_rows, indent) = rendered.expect("第 0 行应已渲染");
    assert!(indent > 0.0, "应计算出悬挂缩进");
    assert_eq!(
        rendered_rows, table_rows,
        "绘制行数必须与行高表一致（悬挂缩进测量 / 绘制共用同一收窄宽度）"
    );
}

#[gpui::test]
async fn cursor_line_tracks_caret_line(cx: &mut TestAppContext) {
    let (mut cx, editor) = open(cx, "one\ntwo\nthree\n").await;
    assert_eq!(editor.read_with(&cx, |e, _| e.cursor_line()), 0);
    cx.simulate_keystrokes("down");
    assert_eq!(editor.read_with(&cx, |e, _| e.cursor_line()), 1);
    cx.simulate_keystrokes("down");
    assert_eq!(editor.read_with(&cx, |e, _| e.cursor_line()), 2);
}

#[gpui::test]
async fn current_line_highlight_is_toggleable(cx: &mut TestAppContext) {
    let (mut cx, editor) = open(cx, "a\nb\n").await;
    assert!(editor.read_with(&cx, |e, _| e.prefs().show_current_line));
    editor.update(&mut cx, |e, cx| {
        let mut prefs = e.prefs().clone();
        prefs.show_current_line = false;
        e.set_prefs(prefs, cx);
    });
    assert!(!editor.read_with(&cx, |e, _| e.prefs().show_current_line));
    // 关掉后仍能正常渲染一帧（不 panic）
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
}

#[gpui::test]
async fn fold_persists_when_lines_inserted_above(cx: &mut TestAppContext) {
    let source = "fn a() {\n    one();\n    two();\n}\n";
    let (mut cx, editor) = open(cx, source).await;

    // 光标在第 0 行，折叠该块
    cx.simulate_keystrokes("secondary-shift-[");
    let folded_before =
        editor.read_with(&cx, |e, _| (e.folds.folded_count(), e.folds.hidden_count()));
    assert_eq!(folded_before.0, 1, "应折叠一个区间");
    assert!(folded_before.1 > 0, "应隐藏块体行");

    // 回到文档最开头并插入一行（折叠区整体下移）
    cx.simulate_keystrokes("secondary-home");
    cx.simulate_keystrokes("enter");
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });

    let (folded_after, hidden_after) =
        editor.read_with(&cx, |e, _| (e.folds.folded_count(), e.folds.hidden_count()));
    assert_eq!(folded_after, 1, "上方插入行后折叠仍应保留");
    assert_eq!(
        hidden_after, folded_before.1,
        "隐藏行数不变（折叠跟住了原代码块）"
    );
}

/// 批量编辑（全部替换）后行高表仍正确：走合并区间增量路径，不整表重测。
///
/// 原先多条 EditRecord 一律 invalidate_all（10k 行约 0.4s 全量重测）；
/// 现在合并成一个覆盖区，只重测波及段。
#[gpui::test]
async fn batch_edit_updates_wrap_table_incrementally(cx: &mut TestAppContext) {
    // 若干长行，确保软换行下每行占多个视觉行；每行都含 cat
    let line = format!("cat {}", "x".repeat(200));
    let text = format!("{line}\n{line}\n{line}\n{line}\n{line}\n");
    let (mut cx, editor) = open(cx, &text).await;

    // 开软换行并让行高表测量一次
    editor.update(&mut cx, |e, cx| {
        let mut prefs = e.prefs().clone();
        prefs.word_wrap = true;
        e.set_prefs(prefs, cx);
    });
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
    let (rows_before, stale_before) = editor.read_with(&cx, |e, _| {
        (
            e.wrap.total_rows(e.doc.line_count()),
            e.wrap.is_full_stale(),
        )
    });
    assert!(!stale_before, "首帧测量后不应处于全量失效状态");
    assert!(rows_before > 5, "长行应折成多个视觉行：{rows_before}");

    // 全部替换：5 行各一处命中 → 5 条 EditRecord（多记录批量编辑）
    editor.update(&mut cx, |e, cx| {
        e.set_search_query("cat", cx);
        e.set_search_replacement("dog", cx);
        let count = e.replace_all(cx);
        assert_eq!(count, 5, "5 行各替换一次");
    });

    let (rows_after, stale_after) = editor.read_with(&cx, |e, _| {
        (
            e.wrap.total_rows(e.doc.line_count()),
            e.wrap.is_full_stale(),
        )
    });
    // 等长替换（cat -> dog），视觉行数应保持不变
    assert_eq!(rows_after, rows_before, "等长替换不改变视觉行数");
    assert!(!stale_after, "批量编辑不应退化成整表重测");
    assert_eq!(
        editor.read_with(&cx, |e, _| e.text().matches("dog").count()),
        5,
        "替换确实生效"
    );

    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
    let rows_drawn = editor.read_with(&cx, |e, _| e.wrap.total_rows(e.doc.line_count()));
    assert_eq!(rows_drawn, rows_before, "渲染后行高表仍一致");
}

#[gpui::test]
async fn ime_offset_conversions_roundtrip_multiline_cjk(cx: &mut TestAppContext) {
    let text = "a中😀\nsecond 行\n";
    let (cx, editor) = open(cx, text).await;
    editor.read_with(&cx, |e, _| {
        let content = e.text();
        let mut byte = 0usize;
        for ch in content.chars() {
            let units = e.offset_to_utf16(byte);
            assert_eq!(
                e.offset_from_utf16(units),
                byte,
                "字符边界往返 @ byte {byte}"
            );
            if ch.len_utf16() == 2 {
                // 代理对中间：应从字符起始处开始
                assert_eq!(e.offset_from_utf16(units + 1), byte, "代理对中间归整");
            }
            byte += ch.len_utf8();
        }
        let end_units = e.offset_to_utf16(content.len());
        assert_eq!(e.offset_from_utf16(end_units), content.len(), "文末往返");
    });
}

#[test]
fn context_click_selection_preserves_selection_inside() {
    // 点在选区内（含起点）→ 保持选区
    assert_eq!(super::context_click_selection(5..10, 7), None);
    assert_eq!(super::context_click_selection(5..10, 5), None);
    // 点在选区外（含终点，Range 不含右端）→ 折叠到点击处
    assert_eq!(super::context_click_selection(5..10, 12), Some(12));
    assert_eq!(super::context_click_selection(5..10, 10), Some(10));
    // 空选区 → 折叠到点击处
    assert_eq!(super::context_click_selection(5..5, 5), Some(5));
}

#[gpui::test]
async fn bookmarks_toggle_and_navigate_with_wrap(cx: &mut TestAppContext) {
    let (mut cx, editor) = open(cx, "a\nb\nc\nd\n").await;
    editor.update(&mut cx, |e, cx| {
        e.restore_cursor(1, 0, cx);
        e.toggle_bookmark_at_cursor(cx);
        e.restore_cursor(3, 0, cx);
        e.toggle_bookmark_at_cursor(cx);
    });
    assert_eq!(
        editor.read_with(&cx, |e, _| e.bookmark_lines().to_vec()),
        vec![1, 3]
    );

    editor.update(&mut cx, |e, cx| {
        e.restore_cursor(0, 0, cx);
        assert!(e.goto_next_bookmark(cx));
    });
    assert_eq!(editor.read_with(&cx, |e, _| e.cursor_line()), 1);
    editor.update(&mut cx, |e, cx| assert!(e.goto_next_bookmark(cx)));
    assert_eq!(editor.read_with(&cx, |e, _| e.cursor_line()), 3);
    // 末尾回绕到第一个
    editor.update(&mut cx, |e, cx| assert!(e.goto_next_bookmark(cx)));
    assert_eq!(editor.read_with(&cx, |e, _| e.cursor_line()), 1);

    // 再次切换移除
    editor.update(&mut cx, |e, cx| {
        e.toggle_bookmark_at_cursor(cx);
    });
    assert_eq!(
        editor.read_with(&cx, |e, _| e.bookmark_lines().to_vec()),
        vec![3]
    );
}

// ---------------------------------------------------------------------------
// 横向滚动：超长行 / Shift+滚轮 / 光标跟随 / 软换行禁用
// ---------------------------------------------------------------------------

fn long_line_text() -> String {
    "0123456789".repeat(60)
}

#[gpui::test]
async fn horizontal_wheel_scrolls_long_line(cx: &mut TestAppContext) {
    use gpui::{ScrollDelta, ScrollWheelEvent, TouchPhase};
    let text = long_line_text();
    let (mut cx, editor) = open(cx, &text).await;
    let (max_x, bounds) = editor.read_with(&cx, |e, _| {
        (e.scroll.max_x(), e.element_bounds.get().expect("首帧边界"))
    });
    assert!(max_x > 0.0, "超长行应有横向可滚动空间：{max_x}");

    cx.simulate_event(ScrollWheelEvent {
        position: bounds.origin + point(px(40.), px(40.)),
        delta: ScrollDelta::Lines(point(-2., 0.)),
        modifiers: Modifiers::default(),
        touch_phase: TouchPhase::Started,
    });
    let (scroll_x, max_x) = editor.read_with(&cx, |e, _| (e.scroll.offset_x(), e.scroll.max_x()));
    assert!(scroll_x > 0.0, "横向滚轮应向右滚动：{scroll_x}");
    assert!(scroll_x <= max_x, "横向位置不能超过上限");
}

#[gpui::test]
async fn shift_wheel_scrolls_horizontally(cx: &mut TestAppContext) {
    use gpui::{ScrollDelta, ScrollWheelEvent, TouchPhase};
    let text = long_line_text();
    let (mut cx, editor) = open(cx, &text).await;
    let bounds = editor
        .read_with(&cx, |e, _| e.element_bounds.get())
        .expect("首帧边界");
    cx.simulate_event(ScrollWheelEvent {
        position: bounds.origin + point(px(40.), px(40.)),
        delta: ScrollDelta::Lines(point(0., -3.)),
        modifiers: Modifiers {
            shift: true,
            ..Default::default()
        },
        touch_phase: TouchPhase::Started,
    });
    let (scroll_x, scroll_y) =
        editor.read_with(&cx, |e, _| (e.scroll.offset_x(), e.scroll.offset()));
    assert!(scroll_x > 0.0, "Shift+滚轮应横向滚动：{scroll_x}");
    assert_eq!(scroll_y, 0.0, "Shift+滚轮不应同时纵向滚动");
}

#[gpui::test]
async fn horizontal_scroll_clamps_to_content_width(cx: &mut TestAppContext) {
    use gpui::{ScrollDelta, ScrollWheelEvent, TouchPhase};
    let text = long_line_text();
    let (mut cx, editor) = open(cx, &text).await;
    let bounds = editor
        .read_with(&cx, |e, _| e.element_bounds.get())
        .expect("首帧边界");
    cx.simulate_event(ScrollWheelEvent {
        position: bounds.origin + point(px(40.), px(40.)),
        delta: ScrollDelta::Lines(point(-100_000., 0.)),
        modifiers: Modifiers::default(),
        touch_phase: TouchPhase::Started,
    });
    let (scroll_x, max_x) = editor.read_with(&cx, |e, _| (e.scroll.offset_x(), e.scroll.max_x()));
    assert_eq!(scroll_x, max_x, "超量横向滚动应钳到上限");
}

#[gpui::test]
async fn cursor_to_line_end_scrolls_horizontally(cx: &mut TestAppContext) {
    let text = long_line_text();
    let (mut cx, editor) = open(cx, &text).await;
    assert_eq!(
        editor.read_with(&cx, |e, _| e.scroll.offset_x()),
        0.0,
        "初始应在最左侧"
    );
    cx.simulate_keystrokes("end");
    let (scroll_x, max_x) = editor.read_with(&cx, |e, _| (e.scroll.offset_x(), e.scroll.max_x()));
    assert!(scroll_x > 0.0, "光标移到超长行末尾应横向滚动：{scroll_x}");
    assert!(scroll_x <= max_x, "光标跟随不能超过上限");
}

#[gpui::test]
async fn shift_wheel_keeps_existing_horizontal_delta(cx: &mut TestAppContext) {
    use gpui::{ScrollDelta, ScrollWheelEvent, TouchPhase};
    let text = long_line_text();
    let (mut cx, editor) = open(cx, &text).await;
    let bounds = editor
        .read_with(&cx, |e, _| e.element_bounds.get())
        .expect("首帧边界");
    // 平台已把 shift+滚轮翻译成横向 delta 且仍上报 shift：不能被覆盖成 0。
    cx.simulate_event(ScrollWheelEvent {
        position: bounds.origin + point(px(40.), px(40.)),
        delta: ScrollDelta::Lines(point(-2., 0.)),
        modifiers: Modifiers {
            shift: true,
            ..Default::default()
        },
        touch_phase: TouchPhase::Started,
    });
    let scroll_x = editor.read_with(&cx, |e, _| e.scroll.offset_x());
    assert!(
        scroll_x > 0.0,
        "Shift + 已有横向 delta 应横向滚动：{scroll_x}"
    );
}

#[gpui::test]
async fn word_wrap_disables_horizontal_scroll(cx: &mut TestAppContext) {
    let text = long_line_text();
    let (mut cx, editor) = open(cx, &text).await;
    enable_wrap(&mut cx, &editor);
    let (offset_x, max_x) = editor.read_with(&cx, |e, _| (e.scroll.offset_x(), e.scroll.max_x()));
    assert_eq!(max_x, 0.0, "软换行下没有横向滚动空间");
    assert_eq!(offset_x, 0.0, "软换行下横向偏移应归零");
}
