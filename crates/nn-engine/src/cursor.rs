//! 光标移动（M1：全局字节坐标，计划书难点 3 的"统一抽象"）。
//!
//! 光标就是全文 Rope 上的一个字节偏移，行结构由 nn-core 派生。
//! 移动命令是纯函数：只计算新偏移，不改文档。
//!
//! * ←/→ 按字素移动，跨行时自然跨行（'\n' 是独立字素簇）
//! * ↑/↓ 行级移动并记忆期望列（字符列；像素列在渲染层成型后升级）
//! * 行首/行尾即 Home/End 语义；文档边界处原地不动

use std::ops::Range;

use unicode_segmentation::UnicodeSegmentation;

use nn_core::TextDocument;

use crate::selection::Selection;

/// 把行内偏移钳到 `[0, text.len()]` 并对齐到字符边界。
///
/// `offset` 是全局字节偏移换算出的行内偏移，可能因陈旧光标 / IME 组词
/// 残留在多字节字符中间——直接切 `&str` 会 panic。
fn clamp_local(text: &str, local: usize) -> usize {
    let mut local = local.min(text.len());
    while local > 0 && !text.is_char_boundary(local) {
        local -= 1;
    }
    local
}

/// ←：行内退一个字素；行首跨到上一行末尾（吃掉 '\n'）；文档首原地不动。
pub fn left(doc: &TextDocument, offset: usize) -> usize {
    if offset == 0 {
        return 0;
    }
    let line_start = doc.line_start(doc.line_of(offset));
    if offset > line_start {
        let text = doc.text_slice(line_start..doc.line_end(doc.line_of(offset)));
        let local = clamp_local(&text, offset - line_start);
        text[..local]
            .graphemes(true)
            .next_back()
            .map_or(line_start, |g| offset - g.len())
    } else {
        // 行首：上一个字素是上一行行尾的 '\n'
        offset - 1
    }
}

/// →：行内进一个字素；行尾跨到下一行行首；文档末原地不动。
pub fn right(doc: &TextDocument, offset: usize) -> usize {
    if offset >= doc.len_bytes() {
        return offset;
    }
    let line = doc.line_of(offset);
    let line_end = doc.line_end(line);
    if offset < line_end {
        let text = doc.text_slice(doc.line_start(line)..line_end);
        let local = clamp_local(&text, offset - doc.line_start(line));
        text[local..]
            .graphemes(true)
            .next()
            .map_or(line_end, |g| offset + g.len())
    } else {
        // 行尾（含最后一行之外的边界）：'\n' 是独立字素
        offset + 1
    }
}

/// 当前光标的列（行内字符数）。视图用它维护 ↑/↓ 的期望列。
pub fn col_of(doc: &TextDocument, offset: usize) -> usize {
    doc.col_of(offset)
}

/// ↑：移到上一行并尽量保持期望列；已在首行原地不动。
pub fn up(doc: &TextDocument, offset: usize, target_col: usize) -> usize {
    let line = doc.line_of(offset);
    if line == 0 {
        offset
    } else {
        doc.offset_at_col(line - 1, target_col)
    }
}

/// ↓：移到下一行并尽量保持期望列；已在末行原地不动。
pub fn down(doc: &TextDocument, offset: usize, target_col: usize) -> usize {
    let line = doc.line_of(offset);
    if line + 1 >= doc.line_count() {
        offset
    } else {
        doc.offset_at_col(line + 1, target_col)
    }
}

/// Ctrl+←：退到行内上一个词界（光标在词首则到再上一词首）；
/// 行首跨到上一行行尾；文档首原地不动。
pub fn word_left(doc: &TextDocument, offset: usize) -> usize {
    if offset == 0 {
        return 0;
    }
    let line = doc.line_of(offset);
    let line_start = doc.line_start(line);
    if offset == line_start {
        return offset - 1;
    }
    let text = doc.text_slice(line_start..doc.line_end(line));
    let local = offset - line_start;
    let mut bounds: Vec<usize> = text.split_word_bound_indices().map(|(i, _)| i).collect();
    bounds.push(text.len());
    // 取最近的非空白词界（词首起退时跳过空格，对齐主流编辑器）
    let target = bounds
        .iter()
        .rev()
        .find(|&&b| b < local && !text[b..local].trim().is_empty())
        .copied()
        .unwrap_or(0);
    line_start + target
}

/// Ctrl+→：进到行内下一个词界；行尾跨到下一行行首；文档末原地不动。
pub fn word_right(doc: &TextDocument, offset: usize) -> usize {
    if offset >= doc.len_bytes() {
        return offset;
    }
    let line = doc.line_of(offset);
    let line_end = doc.line_end(line);
    if offset >= line_end {
        return offset + 1;
    }
    let text = doc.text_slice(doc.line_start(line)..line_end);
    let local = offset - doc.line_start(line);
    let target = text
        .split_word_bound_indices()
        .map(|(i, _)| i)
        .find(|&b| b > local && !text[local..b].trim().is_empty())
        .unwrap_or(text.len());
    doc.line_start(line) + target
}

/// Home：行首。
pub fn line_start(doc: &TextDocument, offset: usize) -> usize {
    doc.line_start(doc.line_of(offset))
}

/// 智能 Home：在「行首缩进后第一个非空白」与「列 0」之间往返。
///
/// - 光标在缩进之后（正文中）→ 移到第一个非空白字符；
/// - 光标在第一个非空白处 → 移到列 0；
/// - 光标在列 0 → 移到第一个非空白处。
///
/// 无缩进行或空行退化为列 0。
pub fn smart_line_start(doc: &TextDocument, offset: usize) -> usize {
    let line = doc.line_of(offset.min(doc.len_bytes()));
    let start = doc.line_start(line);
    let end = doc.line_end(line);
    let text = doc.text_slice(start..end);
    let indent = text.len() - text.trim_start_matches([' ', '\t']).len();
    let first = start + indent;
    if offset > first {
        first
    } else if offset > start {
        start
    } else {
        first
    }
}

/// End：行内容末尾（不含换行）。
pub fn line_end(doc: &TextDocument, offset: usize) -> usize {
    doc.line_end(doc.line_of(offset))
}

/// 双击选词：返回 `offset` 所在词 / 标点 / 空白片段的行内字节区间。
///
/// 词界遵循 UAX-29（与 [`word_left`] / [`word_right`] 同一套规则），
/// 因此 CJK 逐字、拉丁词整体、空白与标点各自成段；点在行尾时取最后一个片段。
pub fn word_range(doc: &TextDocument, offset: usize) -> Option<Range<usize>> {
    let line = doc.line_of(offset.min(doc.len_bytes()));
    let line_start = doc.line_start(line);
    let line_end = doc.line_end(line);
    let text = doc.text_slice(line_start..line_end);
    if text.is_empty() {
        return None;
    }
    // 点在行尾（local == len）时探测最后一个字符；探测点落在多字节字符中间
    // 也不影响下面的区间判断（只做边界比较）。
    let local = offset.min(line_end).saturating_sub(line_start);
    let probe = local.min(text.len().saturating_sub(1));
    text.split_word_bound_indices()
        .find(|(start, segment)| probe >= *start && probe < start + segment.len())
        .map(|(start, segment)| line_start + start..line_start + start + segment.len())
}

/// 三击 / 选行：整行区间（含行尾换行；文档末行不含额外换行）。
pub fn line_range(doc: &TextDocument, offset: usize) -> Range<usize> {
    let line = doc.line_of(offset.min(doc.len_bytes()));
    let start = doc.line_start(line);
    let end = if line + 1 < doc.line_count() {
        doc.line_start(line + 1)
    } else {
        doc.line_end(line)
    };
    start..end
}

/// Alt/Ctrl + 拖拽的列选择（矩形选择）：返回 `anchor` 与 `current` 两行之间
/// 每一行的选区，列范围取两者的字符列区间（含两端之间）。
///
/// 列按**字符数**计（与全局坐标约定一致；Tab 的视觉宽度在渲染层处理）。
/// 行 / 列越界自动钳制；短行退化为行尾的空选区（光标），因此矩形跨过
/// 不同长度的行也不会 panic。
pub fn column_selections(
    doc: &TextDocument,
    anchor_line: usize,
    anchor_col: usize,
    line: usize,
    col: usize,
    tab_width: usize,
) -> Vec<Selection> {
    let line_count = doc.line_count();
    if line_count == 0 {
        return Vec::new();
    }
    let anchor_line = anchor_line.min(line_count - 1);
    let line = line.min(line_count - 1);
    let start_line = anchor_line.min(line);
    let end_line = anchor_line.max(line);
    let start_col = anchor_col.min(col);
    let end_col = anchor_col.max(col);
    (start_line..=end_line)
        .map(|line| {
            let anchor = offset_at_visual_col(doc, line, start_col, tab_width);
            let head = offset_at_visual_col(doc, line, end_col, tab_width);
            Selection { anchor, head }
        })
        .collect()
}

/// 行内字符列 → 可视列：Tab 跳到下一个 `tab_width` 整数倍，其余字符每字 +1。
pub fn visual_col_of(doc: &TextDocument, line: usize, char_col: usize, tab_width: usize) -> usize {
    let tab = tab_width.max(1);
    let text = doc.text_slice(doc.line_start(line)..doc.line_end(line));
    let mut col = 0;
    for (index, ch) in text.chars().enumerate() {
        if index >= char_col {
            break;
        }
        match ch {
            '\t' => col += tab - (col % tab),
            _ => col += 1,
        }
    }
    col
}

/// 可视列 → 行内字节偏移；越过行尾钳到行尾，落在 Tab 内部时对齐到 Tab 之后。
pub fn offset_at_visual_col(
    doc: &TextDocument,
    line: usize,
    visual_col: usize,
    tab_width: usize,
) -> usize {
    let tab = tab_width.max(1);
    let start = doc.line_start(line);
    let text = doc.text_slice(start..doc.line_end(line));
    let mut col = 0;
    let mut byte = start;
    for ch in text.chars() {
        if col >= visual_col {
            break;
        }
        match ch {
            '\t' => col += tab - (col % tab),
            _ => col += 1,
        }
        byte += ch.len_utf8();
    }
    byte
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc() -> TextDocument {
        TextDocument::new("第一行\n第二行")
    }

    #[test]
    fn left_right_cross_lines() {
        let d = doc(); // 第(0..3)一(3..6)行(6..9)\n(9) 第(10..13)二(13..16)行(16..19)
        // → 从行尾跨到下一行行首
        assert_eq!(right(&d, 9), 10);
        assert_eq!(right(&d, 6), 9); // "一" → "行"
        // ← 从行首跨到上一行行尾
        assert_eq!(left(&d, 10), 9);
        assert_eq!(left(&d, 13), 10);
        // 文档边界
        assert_eq!(left(&d, 0), 0);
        assert_eq!(right(&d, 19), 19);
    }

    #[test]
    fn left_right_respect_graphemes() {
        let d = TextDocument::new("中文ab");
        assert_eq!(right(&d, 0), 3);
        assert_eq!(left(&d, 6), 3);
        assert_eq!(left(&d, 3), 0);
    }

    #[test]
    fn up_down_keep_desired_column_in_chars() {
        let d = TextDocument::new("第一行\n第二行");
        // (0 行, col 1) ↓ → 第 1 行 col 1 = 字节 13
        assert_eq!(down(&d, 3, 1), 13);
        // (1 行, col 0) ↑ → 第 0 行行首
        assert_eq!(up(&d, 10, 0), 0);
        // 期望列超出目标行宽 → 钳到行尾
        assert_eq!(down(&d, 0, 99), 19);
        // 行边界不动
        assert_eq!(up(&d, 0, 0), 0);
        assert_eq!(down(&d, 19, 0), 19);
    }

    #[test]
    fn home_end_and_blank_lines() {
        let d = TextDocument::new("甲\n\n乙");
        // 空行也是一行（第 1 行）
        assert_eq!(d.line_count(), 3);
        assert_eq!(line_start(&d, 4), 4);
        assert_eq!(line_end(&d, 4), 4);
        // 空行（列 0）上 ↑ → 上一行 col 0；↓ → 下一行 col 0
        assert_eq!(up(&d, 4, 0), 0);
        assert_eq!(down(&d, 4, 0), 5);
        // 乙行 col 1 上 ↑ → 上一行（空行）列钳制到行尾 4
        assert_eq!(up(&d, 6, 1), 4);
    }

    #[test]
    fn word_range_selects_words_and_punctuation() {
        let d = TextDocument::new("hello 世界, foo");
        // 世界 = 6..12，逐字分界；逗号 = 12..13
        assert_eq!(word_range(&d, 2), Some(0..5));
        assert_eq!(word_range(&d, 7), Some(6..9));
        assert_eq!(word_range(&d, 10), Some(9..12));
        assert_eq!(word_range(&d, 12), Some(12..13));
        // 行尾点选 → 取最后一个词
        assert_eq!(word_range(&d, d.len_bytes()), Some(14..17));
        // 空白片段
        assert_eq!(word_range(&d, 5), Some(5..6));
        // 空行没有可选的片段
        let empty = TextDocument::new("\n");
        assert_eq!(word_range(&empty, 0), None);
    }

    #[test]
    fn smart_line_start_toggles_indent_and_col0() {
        let d = TextDocument::new("    hi");
        // 正文中 → 第一个非空白（offset 4）
        assert_eq!(smart_line_start(&d, 6), 4);
        // 已在第一个非空白 → 列 0
        assert_eq!(smart_line_start(&d, 4), 0);
        // 列 0 → 第一个非空白
        assert_eq!(smart_line_start(&d, 0), 4);
        // 无缩进行 → 列 0
        let plain = TextDocument::new("hi");
        assert_eq!(smart_line_start(&plain, 1), 0);
        // 空行 → 列 0
        let blank = TextDocument::new("\n");
        assert_eq!(smart_line_start(&blank, 0), 0);
    }

    #[test]
    fn line_range_includes_trailing_newline() {
        let d = TextDocument::new("aa\nbb\ncc");
        assert_eq!(line_range(&d, 1), 0..3);
        assert_eq!(line_range(&d, 4), 3..6);
        // 末行不含额外换行
        assert_eq!(line_range(&d, 7), 6..8);
        // 带尾随换行时，最后一行的区间到文档末尾
        let trailing = TextDocument::new("aa\n");
        assert_eq!(line_range(&trailing, 0), 0..3);
    }

    #[test]
    fn column_selections_cover_lines_and_clamp_short_lines() {
        let d = TextDocument::new("abcd\nefgh\nij");
        // 从第 0 行第 1 列拖到第 2 行第 3 列
        let sels = column_selections(&d, 0, 1, 2, 3, 4);
        assert_eq!(sels.len(), 3);
        assert_eq!(sels[0].range(), 1..3);
        assert_eq!(sels[1].range(), 6..8);
        assert_eq!(sels[2].range(), 11..12);

        // 反向拖拽列区间仍然规范化为 start <= end
        let sels = column_selections(&d, 2, 5, 0, 3, 4);
        assert_eq!(sels[0].range(), 3..4);
        assert_eq!(sels[2].range(), 12..12);

        // 同一行拖拽退化为普通选区
        let sels = column_selections(&d, 0, 0, 0, 4, 4);
        assert_eq!(sels.len(), 1);
        assert_eq!(sels[0].range(), 0..4);
    }

    #[test]
    fn visual_col_helpers_expand_tabs() {
        // "\tab"：Tab 占 0..4，a 在 4，b 在 5
        let d = TextDocument::new("\tab");
        assert_eq!(visual_col_of(&d, 0, 0, 4), 0);
        assert_eq!(visual_col_of(&d, 0, 1, 4), 4, "Tab 后为可视列 4");
        assert_eq!(visual_col_of(&d, 0, 2, 4), 5);
        // 反向：可视列 → 字节
        assert_eq!(offset_at_visual_col(&d, 0, 0, 4), 0);
        assert_eq!(offset_at_visual_col(&d, 0, 4, 4), 1, "可视 4 → Tab 之后");
        assert_eq!(offset_at_visual_col(&d, 0, 6, 4), 3, "越过行尾钳到行尾");
    }

    #[test]
    fn column_selections_align_by_visual_column_with_tabs() {
        // 第 0 行以 Tab 缩进，第 1 行以 4 空格缩进：可视列相同则选中相同“视觉区间”
        let d = TextDocument::new("\tab\n    cd\n");
        let sels = column_selections(&d, 0, 4, 1, 6, 4);
        // 行 0 "\tab"：可视 4..6 → 字节 1..3（a、b）
        assert_eq!(sels[0].range(), 1..3);
        // 行 1 "    cd"（行首字节 4）：可视 4..6 → 字节 8..10（c、d）
        assert_eq!(sels[1].range(), 8..10);
    }
}
