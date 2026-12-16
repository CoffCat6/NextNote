//! Minimap（缩略图）：把全文压成一张"密度图"，右侧显示以便全局定位。
//!
//! **性能是这里的唯一难题**：10 万行文件不可能逐行做字形测量。策略——
//!
//! * 每个**逻辑行**对应一条水平细线，长度按该行字符数的对数缩放；
//! * 只取每行的首段语法颜色（syntect 已有结果，不额外解析）；
//! * 垂直方向按"可视高度 / 总行数"采样，**绘制行数恒等于 minimap 高度**，
//!   与文档总行数无关（10 万行与 1 千行画一样多的线）。
//!
//! 本模块只有几何与采样，不依赖 GPUI，可完整 headless 测试。

/// Minimap 宽度（px）。
pub const MINIMAP_WIDTH: f32 = 64.0;
/// 每条线的厚度（px）。最小行距也是它——再小就糊成一片。
pub const MINIMAP_LINE_HEIGHT: f32 = 2.0;
/// 行距上限（px）。小文档放大到这个程度就够，再大就显得空旷。
const MAX_LINE_STRIDE: f32 = 8.0;

/// 计算行距：文档越短，行距越大（放大内容），但有上下限。
///
/// * 下限 `MINIMAP_LINE_HEIGHT`：行距小于线厚会重叠，糊成一片；
/// * 上限 `MAX_LINE_STRIDE`：9 行文档在 678px 里若按比例铺满会是 75px/行，
///   那不像缩略图而像正文，所以封顶。
/// * 大文档行距恒为下限（等距采样，条数已固定）。
pub fn line_stride(total_lines: usize, minimap_height: f32) -> f32 {
    if total_lines == 0 || minimap_height <= 0.0 {
        return MINIMAP_LINE_HEIGHT;
    }
    (minimap_height / total_lines as f32).clamp(MINIMAP_LINE_HEIGHT, MAX_LINE_STRIDE)
}
/// 行太长时线长封顶（避免超长行把缩略图撑满）。
const MAX_LINE_FRACTION: f32 = 0.92;

/// Minimap 最多统计的行数：缩略图只有几百条线，全量算十万行没有意义。
pub const MINIMAP_MAX_ROWS: usize = 50_000;

/// 一条待绘制的缩略线。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MinimapLine {
    /// 相对于 minimap 顶部的 y 偏移（px）。
    pub y: f32,
    /// 线宽（px），已按缩略图宽度缩放。
    pub width: f32,
    /// 该行首段的颜色（`0xRRGGBB`）；空行为 None。
    pub color: Option<u32>,
}

/// 视口指示框（minimap 上的半透明矩形）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MinimapViewport {
    pub y: f32,
    pub height: f32,
}

/// 把一个逻辑行的字符数折算成缩略线宽。
///
/// 用对数缩放：否则一行 500 字符的长行会把缩略图撑满，而 20 字符的普通行
/// 只剩一小截——两者在视觉上都失去区分度。
pub fn line_width(chars: usize, minimap_width: f32) -> f32 {
    if chars == 0 {
        return 0.0;
    }
    let max_width = minimap_width * MAX_LINE_FRACTION;
    // log10(1+chars) 在 chars=1 时为 0.30，chars=100 时约 2.0，压缩比约 6.6 倍
    let scaled = ((chars as f32 + 1.0).log10() / 3.0).min(1.0);
    // 不设下限：短行就该短，硬抬到 1px 会让所有短行看起来一样长
    scaled * max_width
}

/// 采样：决定 minimap 上要画哪些行、画在哪。
///
/// 与上一版的关键区别：**小文档不再拉伸填满**。
///
/// * `总行数 × 行高 <= minimap 高度`（小文档）→ 每行画一条，按真实比例，
///   下方自然留白。9 行的文件就该只占 18px，而不是铺满整个缩略图。
/// * 否则（大文档）→ 等距采样，条数恒等于可视槽位数，保证绘制成本与文档规模无关。
pub fn sample_lines(
    line_chars: &[usize],
    line_colors: &[Option<u32>],
    minimap_height: f32,
    minimap_width: f32,
) -> Vec<MinimapLine> {
    let total = line_chars.len();
    if total == 0 || minimap_height <= 0.0 {
        return Vec::new();
    }
    let slots = slots_for_height(minimap_height);
    let mut lines = Vec::with_capacity(slots.min(total));
    if total <= slots {
        // 小文档：一行一条，行距按内容量放大（封顶 MAX_LINE_STRIDE）
        let stride = line_stride(total, minimap_height);
        for (index, chars) in line_chars.iter().enumerate() {
            lines.push(MinimapLine {
                y: index as f32 * stride,
                width: line_width(*chars, minimap_width),
                color: line_colors.get(index).copied().flatten(),
            });
        }
        return lines;
    }
    // 大文档：等距采样，末条落在最后一行
    for slot in 0..slots {
        let index = if slots == 1 {
            total / 2
        } else {
            slot * (total - 1) / (slots - 1)
        };
        lines.push(MinimapLine {
            y: slot as f32 * MINIMAP_LINE_HEIGHT,
            width: line_width(line_chars[index], minimap_width),
            color: line_colors.get(index).copied().flatten(),
        });
    }
    lines
}
/// 给定 minimap 高度能放多少条线。
pub fn slots_for_height(minimap_height: f32) -> usize {
    if minimap_height <= 0.0 {
        return 0;
    }
    (minimap_height / MINIMAP_LINE_HEIGHT).ceil().max(1.0) as usize
}

/// 计算视口指示框的位置与高度。
///
/// `first_row` / `visible_rows` / `total_rows` 都来自滚动模型（视觉行）。
/// 总行数为 0 时返回铺满的框（空文档）。
pub fn viewport_box(
    first_row: u64,
    visible_rows: u64,
    total_rows: u64,
    minimap_height: f32,
) -> MinimapViewport {
    if total_rows == 0 || minimap_height <= 0.0 {
        return MinimapViewport {
            y: 0.0,
            height: minimap_height.max(0.0),
        };
    }
    let ratio = minimap_height / total_rows as f32;
    // 高度至少 8px，否则长文档里视口框细到看不见
    let height = ((visible_rows as f32) * ratio).max(8.0).min(minimap_height);
    let max_y = (minimap_height - height).max(0.0);
    let y = (first_row as f32 * ratio).clamp(0.0, max_y);
    MinimapViewport { y, height }
}

/// Minimap 上的点击位置 → 目标滚动行。
///
/// 点击处位于 minimap 高度的 `y` 像素：先换算成文档行，再让该行落在视口中心
/// （减去可视行数的一半，并夹到合法范围）。
pub fn row_for_click(click_y: f32, minimap_height: f32, total_rows: u64, visible_rows: u64) -> u64 {
    if total_rows == 0 || minimap_height <= 0.0 {
        return 0;
    }
    let ratio = (click_y / minimap_height).clamp(0.0, 1.0);
    let target = (ratio * total_rows as f32) as u64;
    // 让目标行居中：向上回退半个视口
    let half = visible_rows / 2;
    let centered = target.saturating_sub(half);
    // 上界夹到「最大可滚动位置」：点最底部时应让视口贴底，
    // 而不是把视口顶推到文档末尾之外（那样会留出空白）。
    let max_first = total_rows.saturating_sub(visible_rows.max(1));
    centered.min(max_first)
}

/// 逻辑行 → minimap 上的 y 像素，与 [`sample_lines`] 的布局一致。
///
/// 用于在缩略图上叠加标记（搜索命中 / 选区）。`total_lines` 需与采样时一致
/// （即 `minimap_rows()` 的长度）。小文档按放大行距；大文档按等距采样槽位。
pub fn line_to_y(line: usize, total_lines: usize, minimap_height: f32) -> f32 {
    if total_lines == 0 || minimap_height <= 0.0 {
        return 0.0;
    }
    let line = line.min(total_lines - 1);
    let slots = slots_for_height(minimap_height);
    if total_lines <= slots {
        line as f32 * line_stride(total_lines, minimap_height)
    } else {
        // 与 sample_lines 的 index = slot*(total-1)/(slots-1) 对应的反函数
        let slot = if slots <= 1 {
            0
        } else {
            // round(line*(slots-1)/(total-1))
            let num = line * (slots - 1);
            let den = total_lines - 1;
            (num + den / 2) / den.max(1)
        };
        slot as f32 * MINIMAP_LINE_HEIGHT
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_to_y_matches_sampled_layout() {
        let height = 678.0;
        // 小文档：放大行距
        let stride = line_stride(9, height);
        assert_eq!(line_to_y(0, 9, height), 0.0);
        assert!((line_to_y(8, 9, height) - 8.0 * stride).abs() < 0.01);
        // 大文档：末行落在最后一个采样槽
        let total = 100_000;
        let slots = slots_for_height(height);
        let last = line_to_y(total - 1, total, height);
        assert!((last - (slots - 1) as f32 * MINIMAP_LINE_HEIGHT).abs() < 0.01);
        // 边界
        assert_eq!(line_to_y(5, 0, height), 0.0);
    }

    #[test]
    fn line_width_grows_with_length_but_saturates() {
        let w = |chars| line_width(chars, MINIMAP_WIDTH);
        assert_eq!(w(0), 0.0, "空行无线");
        // 递增但收敛：长行不会把缩略图撑满
        assert!(w(10) < w(100));
        assert!(w(100) < w(1000));
        assert!(w(100_000) <= MINIMAP_WIDTH * MAX_LINE_FRACTION + f32::EPSILON);
        // 短行明显短于长行（不设下限，避免所有短行看起来一样长）
        assert!(w(1) < w(100) / 2.0);
    }

    #[test]
    fn large_documents_sample_to_fixed_slot_count() {
        let height = 400.0;
        let expected = slots_for_height(height);
        // 只有超出可视槽位数的大文档才等距采样
        for total in [expected + 1, 1_000, 10_000, 100_000] {
            let chars = vec![20usize; total];
            let colors = vec![Some(0xff0000u32); total];
            let lines = sample_lines(&chars, &colors, height, MINIMAP_WIDTH);
            assert_eq!(
                lines.len(),
                expected,
                "{total} 行文档的缩略线条数应恒等于可视槽位数"
            );
        }
    }

    /// 小文档**不能**拉伸填满：9 行文件就该只画 9 条、占 18px，
    /// 否则看起来是一整块色带而不是文本缩略图。
    #[test]
    fn small_documents_are_drawn_at_true_scale() {
        let height = 678.0;
        assert!(
            slots_for_height(height) > 9,
            "前提：678px 能容纳远超 9 条线"
        );
        let chars = vec![20usize; 9];
        let colors = vec![None; 9];
        let lines = sample_lines(&chars, &colors, height, MINIMAP_WIDTH);
        assert_eq!(lines.len(), 9, "9 行文件只画 9 条线");
        // 行距被放大到上限 8px：9 行占 64px（8 条间隔），而不是原来的 18px
        let stride = line_stride(9, height);
        assert_eq!(stride, MAX_LINE_STRIDE, "小文档应放大到行距上限");
        // 最后一条的 y = 8 × stride = 64，加自身厚度共 72px
        let bottom = lines[8].y + stride;
        assert!(
            (bottom - 72.0).abs() < 0.01,
            "9 行应占约 72px，实际 {bottom}px"
        );
        // 仍远小于整个高度（不拉伸填满）
        assert!(bottom < height / 2.0);
    }

    #[test]
    fn line_stride_amplifies_small_docs_and_caps() {
        // 极短文档：放大但封顶在 MAX_LINE_STRIDE
        assert_eq!(line_stride(1, 678.0), MAX_LINE_STRIDE);
        assert_eq!(line_stride(9, 678.0), MAX_LINE_STRIDE);
        // 中等文档：按比例，落在上下限之间
        let mid = line_stride(200, 678.0);
        assert!(
            mid > MINIMAP_LINE_HEIGHT && mid < MAX_LINE_STRIDE,
            "实得 {mid}"
        );
        // 大文档：退到下限（等距采样后条数已固定）
        assert_eq!(line_stride(10_000, 678.0), MINIMAP_LINE_HEIGHT);
        // 边界
        assert_eq!(line_stride(0, 678.0), MINIMAP_LINE_HEIGHT);
        assert_eq!(line_stride(9, 0.0), MINIMAP_LINE_HEIGHT);
    }

    #[test]
    fn small_document_lines_are_evenly_spaced() {
        let chars = vec![10usize; 5];
        let colors = vec![None; 5];
        let height = 400.0;
        let lines = sample_lines(&chars, &colors, height, MINIMAP_WIDTH);
        // 行距由 line_stride 决定（小文档放大到上限），不是固定 2px
        let stride = line_stride(5, height);
        assert_eq!(stride, MAX_LINE_STRIDE);
        for (index, line) in lines.iter().enumerate() {
            assert_eq!(
                line.y,
                index as f32 * stride,
                "第 {index} 条应按统一行距排列"
            );
        }
    }

    #[test]
    fn sampling_covers_first_and_last_line() {
        let total = 1000usize;
        let mut chars = vec![10usize; total];
        chars[0] = 200;
        chars[total - 1] = 200;
        let colors = vec![None; total];
        let lines = sample_lines(&chars, &colors, 400.0, MINIMAP_WIDTH);
        // 首条应代表第 0 行（长行 → 线更宽），末条应接近最后一行
        let longest = lines.iter().map(|l| l.width).fold(0.0f32, f32::max);
        assert!(lines[0].width >= longest - 0.001, "首条应反映首行的长内容");
        assert!(
            lines[lines.len() - 1].width > line_width(10, MINIMAP_WIDTH),
            "末条应反映末行的长内容，而不是被截断成普通行"
        );
    }

    #[test]
    fn sampling_handles_empty_and_tiny_documents() {
        assert!(sample_lines(&[], &[], 400.0, MINIMAP_WIDTH).is_empty());
        // 单行文档：只画 1 条，不再重复填满（那样会像一整块色带）
        let lines = sample_lines(&[5], &[Some(0x00ff00)], 400.0, MINIMAP_WIDTH);
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].y, 0.0);
        assert_eq!(lines[0].color, Some(0x00ff00));
    }

    #[test]
    fn viewport_box_has_minimum_height() {
        // 10 万行里可视 40 行：真实比例只有 0.16px，必须抬到 8px 才看得见
        let vp = viewport_box(50_000, 40, 100_000, 400.0);
        assert_eq!(vp.height, 8.0, "视口框最小 8px");
        assert!(vp.y >= 0.0 && vp.y + vp.height <= 400.0 + f32::EPSILON);
    }

    #[test]
    fn viewport_box_tracks_scroll_and_clamps_at_bottom() {
        let top = viewport_box(0, 100, 1000, 400.0);
        let bottom = viewport_box(1000, 100, 1000, 400.0);
        assert_eq!(top.y, 0.0, "滚动到顶时框贴顶");
        assert_eq!(
            bottom.y + bottom.height,
            400.0,
            "滚动到底时框应贴底（不越界）"
        );
    }

    #[test]
    fn click_maps_to_centered_row() {
        // 点正中间：目标行 ≈ 总行数一半，再向上回退半个视口
        let row = row_for_click(200.0, 400.0, 1000, 40);
        assert_eq!(row, 500 - 20);
        // 点顶部 / 底部夹到合法范围
        assert_eq!(row_for_click(0.0, 400.0, 1000, 40), 0);
        // 点击底部：让视口贴底而不是把首行推到 999（那样后面会空白）
        // max_first = 1000 - 40 = 960
        assert_eq!(row_for_click(400.0, 400.0, 1000, 40), 960);
    }

    #[test]
    fn empty_document_is_safe() {
        assert_eq!(row_for_click(100.0, 400.0, 0, 40), 0);
        let vp = viewport_box(0, 0, 0, 400.0);
        assert_eq!(vp.y, 0.0);
        assert_eq!(vp.height, 400.0, "空文档视口铺满");
        assert_eq!(slots_for_height(0.0), 0);
    }
}
