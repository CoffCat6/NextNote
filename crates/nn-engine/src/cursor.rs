//! 光标移动（M1：全局字节坐标，计划书难点 3 的"统一抽象"）。
//!
//! 光标就是全文 Rope 上的一个字节偏移，行结构由 nn-core 派生。
//! 移动命令是纯函数：只计算新偏移，不改文档。
//!
//! * ←/→ 按字素移动，跨行时自然跨行（'\n' 是独立字素簇）
//! * ↑/↓ 行级移动并记忆期望列（字符列；像素列在渲染层成型后升级）
//! * 行首/行尾即 Home/End 语义；文档边界处原地不动

use unicode_segmentation::UnicodeSegmentation;

use nn_core::TextDocument;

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

/// End：行内容末尾（不含换行）。
pub fn line_end(doc: &TextDocument, offset: usize) -> usize {
    doc.line_end(doc.line_of(offset))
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
}
