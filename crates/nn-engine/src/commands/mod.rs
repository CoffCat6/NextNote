//! 编辑命令（M1 W6-8：键盘命令状态机）。
//!
//! 命令 = 文档原语调用 + 逆操作入撤销栈 + 选区更新。所有移动命令
//! 按 `extend`（shift 按住）决定是否延伸选区。
//!
//! nextnote 无 Markdown 块模型：Enter 即"删选区 + 插换行"（需要继承
//! 缩进的调用方随后调用 [`editing::auto_indent`]），缩进/反缩进为纯行
//! 前缀空格操作，智能配对由 [`editing::SmartPairs`] 参数化。

mod editing;
mod formatting;

pub use editing::{
    SmartPairs, auto_indent, auto_indent_with, backspace, dedent_on_close_brace, delete_forward,
    delete_line, delete_range, delete_to_line_end, delete_to_line_start, delete_word_left,
    delete_word_right, enter, indent_with, insert_line_above, insert_line_below, insert_smart_text,
    insert_text, join_lines, move_document_end, move_document_start, move_down, move_end,
    move_home, move_left, move_page_down, move_page_up, move_right, move_smart_home, move_up,
    move_word_left, move_word_right, outdent_with, paste, paste_rectangular, replace_range,
    select_all, select_line, selection_text, settled, smart_backspace, toggle_block_comment,
    toggle_line_comment, transpose_chars,
};
pub use formatting::{
    CaseMode, SortMode, dedupe_lines, duplicate_lines, duplicate_lines_multi, move_lines_down,
    move_lines_down_multi, move_lines_up, move_lines_up_multi, remove_blank_lines, reverse_lines,
    sort_lines, sort_lines_with, spaces_to_tabs, tabs_to_spaces, transform_case,
    trim_trailing_whitespace, wrap_or_insert_pair, wrap_selection,
};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::history::History;
    use crate::selection::Selection;
    use nn_core::TextDocument;

    fn t(ms: u64) -> std::time::Instant {
        std::time::Instant::now() + std::time::Duration::from_millis(ms)
    }

    #[test]
    fn typing_over_selection_replaces_it() {
        let mut doc = TextDocument::new("甲乙丙");
        let mut hist = History::new();
        let mut sel = Selection {
            anchor: 0,
            head: 6, // "甲乙"
        };
        insert_text(&mut doc, &mut sel, &mut hist, "X", t(0));
        assert_eq!(doc.text(), "X丙");
        assert_eq!(sel, Selection::collapsed(1));
    }

    #[test]
    fn backspace_and_delete_forward_on_selection() {
        let mut doc = TextDocument::new("甲乙丙");
        let mut hist = History::new();
        let mut sel = Selection { anchor: 0, head: 6 };
        delete_forward(&mut doc, &mut sel, &mut hist, t(0));
        assert_eq!(doc.text(), "丙");
        assert_eq!(sel, Selection::collapsed(0));
        // 撤销恢复
        hist.undo(&mut doc);
        assert_eq!(doc.text(), "甲乙丙");
    }

    #[test]
    fn selection_movement_extend_and_collapse() {
        let doc = TextDocument::new("甲乙\n丙丁");
        let mut sel = Selection::collapsed(0);
        move_right(&doc, &mut sel, true);
        move_right(&doc, &mut sel, true);
        assert_eq!(sel.range(), 0..6);
        // 不按 shift：塌缩
        move_right(&doc, &mut sel, false);
        assert_eq!(sel, Selection::collapsed(7)); // 行尾 → 下一行行首
        // shift 反向：head 越过 anchor
        move_left(&doc, &mut sel, true);
        move_left(&doc, &mut sel, true);
        move_left(&doc, &mut sel, true);
        assert_eq!(sel.range(), 0..7);
        assert!(sel.is_reversed());
        select_all(&doc, &mut sel);
        assert_eq!(sel.range(), 0..doc.len_bytes());
    }

    #[test]
    fn word_movement() {
        let doc = TextDocument::new("hello 世界x foo");
        // hello=0..5 ' '=5 世界=6..12 x=12..13 ' '=13 foo=14..17
        // UAX-29：拉丁词按词分界，汉字逐字分界
        let mut sel = Selection::collapsed(17);
        move_word_left(&doc, &mut sel, false);
        assert_eq!(sel.head, 14); // foo 首（跳过空格）
        move_word_left(&doc, &mut sel, false);
        assert_eq!(sel.head, 12); // x 首
        move_word_left(&doc, &mut sel, false);
        assert_eq!(sel.head, 9); // 界 首
        move_word_left(&doc, &mut sel, false);
        assert_eq!(sel.head, 6); // 世 首（跳过空格）
        move_word_right(&doc, &mut sel, false);
        assert_eq!(sel.head, 9);
        move_word_right(&doc, &mut sel, false);
        assert_eq!(sel.head, 12);
        move_word_right(&doc, &mut sel, false);
        assert_eq!(sel.head, 13); // x 尾
        move_word_right(&doc, &mut sel, false);
        assert_eq!(sel.head, 17); // 跳过空格到 foo 尾（文档末）
    }

    #[test]
    fn enter_deletes_selection_then_inserts_newline() {
        let mut doc = TextDocument::new("甲乙丙");
        let mut hist = History::new();
        let mut sel = Selection { anchor: 0, head: 6 }; // "甲乙"
        enter(&mut doc, &mut sel, &mut hist, t(0));
        // 删选区 → "丙"；插换行 → "\n丙"
        assert_eq!(doc.text(), "\n丙");
        assert_eq!(sel, Selection::collapsed(1));
        // 空选区：单换行
        enter(&mut doc, &mut sel, &mut hist, t(1000));
        assert_eq!(doc.text(), "\n\n丙");
        assert_eq!(sel, Selection::collapsed(2));
        // 删选区 / 两次换行因命令类型切换（Delete→Input）各自成独立事务
        hist.undo(&mut doc);
        assert_eq!(doc.text(), "\n丙");
        hist.undo(&mut doc);
        assert_eq!(doc.text(), "丙");
        hist.undo(&mut doc);
        assert_eq!(doc.text(), "甲乙丙");
    }

    #[test]
    fn wrap_selection_toggles_bold() {
        let mut doc = TextDocument::new("甲乙丙");
        let mut hist = History::new();
        let mut sel = Selection { anchor: 0, head: 6 };
        wrap_selection(&mut doc, &mut sel, &mut hist, "**", "**", t(0));
        assert_eq!(doc.text(), "**甲乙**丙");
        assert_eq!(sel.range(), 2..8); // 包裹后的内容仍被选中
        // 再按一次 → 取消（间隔超过 800ms 成组窗 → 独立事务）
        wrap_selection(&mut doc, &mut sel, &mut hist, "**", "**", t(1000));
        assert_eq!(doc.text(), "甲乙丙");
        assert_eq!(sel.range(), 0..6);
        hist.undo(&mut doc);
        assert_eq!(doc.text(), "**甲乙**丙");
    }

    #[test]
    fn wrap_selection_noop_on_collapsed() {
        let mut doc = TextDocument::new("甲乙");
        let mut hist = History::new();
        let mut sel = Selection::collapsed(3);
        wrap_selection(&mut doc, &mut sel, &mut hist, "**", "**", t(0));
        assert_eq!(doc.text(), "甲乙");
    }

    #[test]
    fn paste_replaces_selection() {
        let mut doc = TextDocument::new("甲乙\n丙丁");
        let mut hist = History::new();
        let mut sel = Selection { anchor: 0, head: 6 };
        paste(&mut doc, &mut sel, &mut hist, "XY", t(0));
        assert_eq!(doc.text(), "XY\n丙丁");
        // 粘贴含换行文本 → 原样落盘
        paste(&mut doc, &mut sel, &mut hist, "\n\n新段", t(100));
        assert_eq!(doc.text(), "XY\n\n新段\n丙丁");
    }

    #[test]
    fn indent_and_outdent_two_spaces() {
        let mut doc = TextDocument::new("- 项 1\n- 项 2");
        let mut hist = History::new();
        let mut sel = Selection::collapsed(0);
        indent_with(&mut doc, &mut sel, &mut hist, 2, t(0));
        assert_eq!(doc.text(), "  - 项 1\n- 项 2");
        assert_eq!(sel.head, 2);

        outdent_with(&mut doc, &mut sel, &mut hist, 2, t(100));
        assert_eq!(doc.text(), "- 项 1\n- 项 2");
        assert_eq!(sel.head, 0);
    }

    #[test]
    fn indent_with_four_spaces_roundtrip() {
        let mut doc = TextDocument::new("hello");
        let mut sel = Selection::collapsed(2);
        let mut hist = History::new();
        indent_with(&mut doc, &mut sel, &mut hist, 4, t(0));
        assert_eq!(doc.text(), "    hello");
        assert_eq!(sel.head, 6);
        outdent_with(&mut doc, &mut sel, &mut hist, 4, t(100));
        assert_eq!(doc.text(), "hello");
        assert_eq!(sel.head, 2);
    }

    #[test]
    fn wrap_or_insert_pair_handles_collapsed_and_toggle() {
        let mut doc = TextDocument::new("hello");
        let mut hist = History::new();
        let mut sel = Selection::collapsed(5);
        wrap_or_insert_pair(&mut doc, &mut sel, &mut hist, "`", "`", t(0));
        assert_eq!(doc.text(), "hello``");
        assert_eq!(sel.head, 6);

        // 再按一次空对自动剥离
        wrap_or_insert_pair(&mut doc, &mut sel, &mut hist, "`", "`", t(1000));
        assert_eq!(doc.text(), "hello");
        assert_eq!(sel.head, 5);
    }

    #[test]
    fn move_lines_and_duplicate_preserve_relative_caret() {
        let mut doc = TextDocument::new("alpha\nbeta\ngamma");
        let mut hist = History::new();
        let mut sel = Selection::collapsed(8); // "be|ta"

        assert!(move_lines_up(&mut doc, &mut sel, &mut hist, t(0)));
        assert_eq!(doc.text(), "beta\nalpha\ngamma");
        assert_eq!(sel.head, 2);

        assert!(move_lines_down(&mut doc, &mut sel, &mut hist, t(1000)));
        assert_eq!(doc.text(), "alpha\nbeta\ngamma");
        assert_eq!(sel.head, 8);

        duplicate_lines(&mut doc, &mut sel, &mut hist, t(2000));
        assert_eq!(doc.text(), "alpha\nbeta\nbeta\ngamma");
        assert_eq!(doc.line_of(sel.head), 2);
    }

    #[test]
    fn smart_pair_inserts_skips_wraps_and_deletes_pairs() {
        let mut doc = TextDocument::new("");
        let mut hist = History::new();
        let mut sel = Selection::collapsed(0);
        let pairs = SmartPairs::code();

        // 自动补全括号并将光标置于中间
        insert_smart_text(&mut doc, &mut sel, &mut hist, &pairs, "(", t(0));
        assert_eq!(doc.text(), "()");
        assert_eq!(sel.head, 1);

        // 空配对内 Backspace 一并删除左右括号
        smart_backspace(&mut doc, &mut sel, &mut hist, &pairs, t(100));
        assert_eq!(doc.text(), "");
        assert_eq!(sel.head, 0);

        // 括号内输入内容后按右括号跳过（不重复插入）
        insert_smart_text(&mut doc, &mut sel, &mut hist, &pairs, "(", t(200));
        insert_smart_text(&mut doc, &mut sel, &mut hist, &pairs, "x", t(300));
        insert_smart_text(&mut doc, &mut sel, &mut hist, &pairs, ")", t(400));
        assert_eq!(doc.text(), "(x)");
        assert_eq!(sel.head, 3);

        // 单词内单引号不自动补全（如 don't）
        insert_smart_text(&mut doc, &mut sel, &mut hist, &pairs, " don", t(500));
        insert_smart_text(&mut doc, &mut sel, &mut hist, &pairs, "'", t(600));
        insert_smart_text(&mut doc, &mut sel, &mut hist, &pairs, "t", t(700));
        assert_eq!(doc.text(), "(x) don't");

        // 选中已输入文本按开符直接包裹（内容仍被选中；随后的 ' 原样保留）
        sel = Selection { anchor: 4, head: 7 }; // 选中 don
        insert_smart_text(&mut doc, &mut sel, &mut hist, &pairs, "\"", t(800));
        assert_eq!(doc.text(), "(x) \"don\"'t");
        assert_eq!(sel.range(), 5..8);
    }

    #[test]
    fn auto_indent_copies_previous_leading_whitespace() {
        let mut doc = TextDocument::new("    缩进行");
        let mut hist = History::new();
        let mut sel = Selection::collapsed(doc.len_bytes());
        enter(&mut doc, &mut sel, &mut hist, t(0)); // → "    缩进行\n"，光标新行行首
        auto_indent(&mut doc, &mut sel, &mut hist, t(100));
        assert_eq!(doc.text(), "    缩进行\n    ");
        assert_eq!(sel.head, doc.len_bytes());

        // Tab 缩进同样原样继承（Tab/空格混用不重排）
        let mut doc = TextDocument::new("\t函数()");
        let mut sel = Selection::collapsed(doc.len_bytes());
        enter(&mut doc, &mut sel, &mut hist, t(200));
        auto_indent(&mut doc, &mut sel, &mut hist, t(300));
        assert_eq!(doc.text(), "\t函数()\n\t");
    }

    #[test]
    fn auto_indent_adds_one_level_after_open_bracket() {
        // 上一行以前导空白 + "{" 结尾 → 复制前导空白 + 额外一层（4 空格）
        let mut doc = TextDocument::new("    if ok {");
        let mut hist = History::new();
        let mut sel = Selection::collapsed(doc.len_bytes());
        enter(&mut doc, &mut sel, &mut hist, t(0));
        auto_indent(&mut doc, &mut sel, &mut hist, t(100));
        assert_eq!(doc.text(), "    if ok {\n        ");
        assert_eq!(sel.head, doc.len_bytes());

        // 上一行无前导空白 + "{" → 仅加一层缩进
        let mut doc = TextDocument::new("fn main() {");
        let mut sel = Selection::collapsed(doc.len_bytes());
        enter(&mut doc, &mut sel, &mut hist, t(200));
        auto_indent(&mut doc, &mut sel, &mut hist, t(300));
        assert_eq!(doc.text(), "fn main() {\n    ");
    }

    #[test]
    fn auto_indent_noop_on_first_line_and_plain_prev() {
        let mut hist = History::new();

        // 首行：无上一行，原地不动
        let mut doc = TextDocument::new("顶行");
        let mut sel = Selection::collapsed(0);
        auto_indent(&mut doc, &mut sel, &mut hist, t(0));
        assert_eq!(doc.text(), "顶行");
        assert_eq!(sel.head, 0);

        // 上一行无前导空白且非开括号行尾 → 不插入
        let mut doc = TextDocument::new("顶行\n");
        let mut sel = Selection::collapsed(doc.len_bytes());
        auto_indent(&mut doc, &mut sel, &mut hist, t(100));
        assert_eq!(doc.text(), "顶行\n");
        assert_eq!(sel.head, doc.len_bytes());

        // 空上一行（Enter 连按）→ 无缩进可继承
        let mut doc = TextDocument::new("");
        let mut sel = Selection::collapsed(0);
        enter(&mut doc, &mut sel, &mut hist, t(200));
        auto_indent(&mut doc, &mut sel, &mut hist, t(300));
        assert_eq!(doc.text(), "\n");
    }

    #[test]
    fn toggle_line_comment_adds_and_removes_with_indent() {
        let mut hist = History::new();
        let mut doc = TextDocument::new("fn a() {\n    let x = 1;\n\n    let y = 2;\n}");
        let mut sel = Selection {
            anchor: doc.line_start(1),
            head: doc.line_end(3),
        };
        toggle_line_comment(&mut doc, &mut sel, &mut hist, "//", t(0));
        assert_eq!(
            doc.text(),
            "fn a() {\n    // let x = 1;\n\n    // let y = 2;\n}"
        );
        // 空行不参与，也不被插入注释
        assert!(doc.text().contains("\n\n"));
        toggle_line_comment(&mut doc, &mut sel, &mut hist, "//", t(1));
        assert_eq!(doc.text(), "fn a() {\n    let x = 1;\n\n    let y = 2;\n}");
    }

    #[test]
    fn toggle_line_comment_mixed_lines_adds_to_all() {
        let mut hist = History::new();
        let mut doc = TextDocument::new("# one\n# two");
        let mut sel = Selection {
            anchor: 0,
            head: doc.len_bytes(),
        };
        toggle_line_comment(&mut doc, &mut sel, &mut hist, "//", t(0));
        assert_eq!(doc.text(), "// # one\n// # two");
    }

    #[test]
    fn toggle_line_comment_ignores_empty_prefix_and_blank_selection() {
        let mut hist = History::new();
        let mut doc = TextDocument::new("abc");
        let mut sel = Selection::collapsed(1);
        toggle_line_comment(&mut doc, &mut sel, &mut hist, "", t(0));
        assert_eq!(doc.text(), "abc");

        let mut doc = TextDocument::new("\n\n");
        let mut sel = Selection {
            anchor: 0,
            head: doc.len_bytes(),
        };
        toggle_line_comment(&mut doc, &mut sel, &mut hist, "//", t(1));
        assert_eq!(doc.text(), "\n\n");
    }

    #[test]
    fn transform_case_on_selection_and_current_line() {
        let mut hist = History::new();
        let mut doc = TextDocument::new("hello world\nsecond line");
        let mut sel = Selection {
            anchor: 0,
            head: 11,
        };
        assert!(transform_case(
            &mut doc,
            &mut sel,
            &mut hist,
            CaseMode::Upper,
            t(0)
        ));
        assert_eq!(doc.text(), "HELLO WORLD\nsecond line");
        assert_eq!(sel.range(), 0..11);

        hist.undo(&mut doc);
        assert_eq!(doc.text(), "hello world\nsecond line");

        // 无选区 → 当前行；title 不把 don't 拆成 Don'T
        let mut doc = TextDocument::new("don't panic");
        let mut sel = Selection::collapsed(3);
        assert!(transform_case(
            &mut doc,
            &mut sel,
            &mut hist,
            CaseMode::Title,
            t(1000)
        ));
        assert_eq!(doc.text(), "Don't Panic");

        let mut doc = TextDocument::new("MiXeD");
        let mut sel = Selection::collapsed(0);
        assert!(transform_case(
            &mut doc,
            &mut sel,
            &mut hist,
            CaseMode::Lower,
            t(2000)
        ));
        assert_eq!(doc.text(), "mixed");
    }

    #[test]
    fn case_styles_camel_pascal_snake_kebab_constant() {
        let mut h = History::new();
        let cases = [
            (CaseMode::Camel, "helloWorld"),
            (CaseMode::Pascal, "HelloWorld"),
            (CaseMode::Snake, "hello_world"),
            (CaseMode::Kebab, "hello-world"),
            (CaseMode::Constant, "HELLO_WORLD"),
        ];
        for (mode, expected) in cases {
            let mut doc = TextDocument::new("Hello world");
            let mut sel = Selection {
                anchor: 0,
                head: doc.len_bytes(),
            };
            assert!(transform_case(&mut doc, &mut sel, &mut h, mode, t(0)));
            assert_eq!(doc.text(), expected, "{mode:?}");
        }
    }

    #[test]
    fn case_split_handles_acronyms_and_separators() {
        let mut h = History::new();
        let mut doc = TextDocument::new("HTTPServer_response");
        let mut sel = Selection {
            anchor: 0,
            head: doc.len_bytes(),
        };
        assert!(transform_case(
            &mut doc,
            &mut sel,
            &mut h,
            CaseMode::Camel,
            t(0)
        ));
        assert_eq!(doc.text(), "httpServerResponse");
    }

    #[test]
    fn sort_lines_with_modes() {
        let mut h = History::new();
        let base = "banana\nApple\ncherry";

        let mut doc = TextDocument::new(base);
        let mut sel = Selection {
            anchor: 0,
            head: doc.len_bytes(),
        };
        assert!(sort_lines_with(
            &mut doc,
            &mut sel,
            &mut h,
            t(0),
            SortMode::IgnoreCase,
        ));
        assert_eq!(doc.text(), "Apple\nbanana\ncherry");

        let mut doc = TextDocument::new(base);
        let mut sel = Selection {
            anchor: 0,
            head: doc.len_bytes(),
        };
        assert!(sort_lines_with(
            &mut doc,
            &mut sel,
            &mut h,
            t(1000),
            SortMode::Descending,
        ));
        assert_eq!(doc.text(), "cherry\nbanana\nApple");

        let mut doc = TextDocument::new(base);
        let mut sel = Selection {
            anchor: 0,
            head: doc.len_bytes(),
        };
        assert!(sort_lines_with(
            &mut doc,
            &mut sel,
            &mut h,
            t(2000),
            SortMode::ByLength,
        ));
        assert_eq!(doc.text(), "Apple\nbanana\ncherry");
    }

    #[test]
    fn line_transforms_are_single_transactions() {
        let mut hist = History::new();
        let mut doc = TextDocument::new("b\na\nb\n\n  c  \n");
        let mut sel = Selection {
            anchor: 0,
            head: doc.len_bytes(),
        };
        assert!(sort_lines(&mut doc, &mut sel, &mut hist, t(0)));
        assert_eq!(doc.text(), "\n  c  \na\nb\nb\n");

        assert!(dedupe_lines(&mut doc, &mut sel, &mut hist, t(1000)));
        assert_eq!(doc.text(), "\n  c  \na\nb\n");

        assert!(remove_blank_lines(&mut doc, &mut sel, &mut hist, t(2000)));
        assert_eq!(doc.text(), "  c  \na\nb\n");

        assert!(trim_trailing_whitespace(
            &mut doc,
            &mut sel,
            &mut hist,
            t(3000)
        ));
        assert_eq!(doc.text(), "  c\na\nb\n");

        assert!(reverse_lines(&mut doc, &mut sel, &mut hist, t(4000)));
        assert_eq!(doc.text(), "b\na\n  c\n");

        // 一次 Ctrl+Z 只撤回最后一个事务
        hist.undo(&mut doc);
        assert_eq!(doc.text(), "  c\na\nb\n");
    }

    #[test]
    fn trim_trailing_whitespace_without_selection_uses_current_line() {
        let mut hist = History::new();
        let mut doc = TextDocument::new("a  \nb\t\t\nc");
        let mut sel = Selection::collapsed(1);
        assert!(trim_trailing_whitespace(
            &mut doc,
            &mut sel,
            &mut hist,
            t(0)
        ));
        assert_eq!(doc.text(), "a\nb\t\t\nc");
        // 光标留在原行内，不把整行选区强加给用户
        assert_eq!(doc.line_of(sel.head), 0);
    }

    #[test]
    fn tab_and_space_indent_conversion_roundtrip() {
        let mut hist = History::new();
        let mut doc = TextDocument::new("\t\tif x {\n\t    y();\n}");
        let mut sel = Selection {
            anchor: 0,
            head: doc.len_bytes(),
        };
        assert!(tabs_to_spaces(&mut doc, &mut sel, &mut hist, 4, t(0)));
        assert_eq!(doc.text(), "        if x {\n        y();\n}");

        assert!(spaces_to_tabs(&mut doc, &mut sel, &mut hist, 4, t(1000)));
        assert_eq!(doc.text(), "\t\tif x {\n\t\ty();\n}");
    }

    #[test]
    fn page_and_document_movement() {
        let doc = TextDocument::new("0\n1\n2\n3\n4\n5");
        let mut sel = Selection::collapsed(4); // 行 2 列 1
        move_page_down(&doc, &mut sel, 2, 1, false);
        assert_eq!(doc.line_of(sel.head), 4);
        move_page_up(&doc, &mut sel, 1, 1, false);
        assert_eq!(doc.line_of(sel.head), 3);

        move_document_start(&mut sel, false);
        assert_eq!(sel.head, 0);
        move_document_end(&doc, &mut sel, false);
        assert_eq!(sel.head, doc.len_bytes());
    }

    #[test]
    fn select_line_includes_newline() {
        let doc = TextDocument::new("aa\nbb\ncc");
        let mut sel = Selection::collapsed(4);
        select_line(&doc, &mut sel);
        assert_eq!(sel.range(), 3..6);
        // 末行不吞下一行（也没有下一行）
        let mut sel = Selection::collapsed(7);
        select_line(&doc, &mut sel);
        assert_eq!(sel.range(), 6..8);
    }

    #[test]
    fn paste_rectangular_distributes_lines_to_cursors() {
        let mut doc = TextDocument::new("aa\nbb\ncc\ndd\nee\n");
        let mut cursors = vec![
            Selection::collapsed(0),
            Selection::collapsed(6),
            Selection::collapsed(12),
        ];
        let mut hist = History::new();
        paste_rectangular(&mut doc, &mut cursors, &mut hist, "11\n22\n33\n", t(0));
        assert_eq!(doc.text(), "11aa\nbb\n22cc\ndd\n33ee\n");
        assert_eq!(cursors[0].head, 2, "光标 A 应落到插入行的末尾");
        assert_eq!(cursors[1].head, 8);
        assert_eq!(cursors[2].head, 14);
    }

    #[test]
    fn paste_rectangular_single_line_all_cursors() {
        let mut doc = TextDocument::new("x\ny\nz\n");
        let mut cursors = vec![
            Selection::collapsed(0),
            Selection::collapsed(2),
            Selection::collapsed(4),
        ];
        let mut hist = History::new();
        paste_rectangular(&mut doc, &mut cursors, &mut hist, "K\n", t(0));
        assert_eq!(doc.text(), "Kx\nKy\nKz\n");
    }

    #[test]
    fn paste_rectangular_single_cursor_takes_first_line() {
        // 单光标矩形粘贴：只取第一行（普通粘贴由 UI 用 commands::paste 走完整文本）。
        let mut doc = TextDocument::new("");
        let mut cursors = vec![Selection::collapsed(0)];
        let mut hist = History::new();
        paste_rectangular(&mut doc, &mut cursors, &mut hist, "line1\nline2\n", t(0));
        assert_eq!(doc.text(), "line1");
    }
}
