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
/// 每条线的厚度（px）。
pub const MINIMAP_LINE_HEIGHT: f32 = 2.0;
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
/// `line_chars[i]` 是第 i 行的字符数，`line_colors[i]` 是它的首段颜色。
/// 返回的条目数恒为 `ceil(minimap_height / MINIMAP_LINE_HEIGHT)`，
/// 因此绘制成本与文档规模无关。
///
/// 采样方式：第 k 条线代表原文中的第 `k * total / slots` 行（等距抽样）。
/// 这保证了文档首尾都能出现在缩略图里，不会因为跳过中间部分而失真。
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
    let mut lines = Vec::with_capacity(slots);
    for slot in 0..slots {
        // 等距抽样，且**保证末条落在最后一行**：
        // 直接用 slot * total / slots 时，最后一条最多到 total - total/slots，
        // 长文档末段不会出现在缩略图里。改为按 slots-1 均分。
        let index = if slots == 1 {
            total / 2
        } else {
            slot * (total - 1) / (slots - 1)
        };
        let chars = line_chars[index];
        let color = line_colors.get(index).copied().flatten();
        lines.push(MinimapLine {
            y: slot as f32 * MINIMAP_LINE_HEIGHT,
            width: line_width(chars, minimap_width),
            color,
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

#[cfg(test)]
mod tests {
    use super::*;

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
    fn sample_count_depends_on_height_not_document_size() {
        let height = 400.0;
        let expected = slots_for_height(height);
        for total in [10usize, 100, 10_000, 100_000] {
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
        let lines = sample_lines(&[5], &[Some(0x00ff00)], 400.0, MINIMAP_WIDTH);
        assert_eq!(lines.len(), slots_for_height(400.0));
        // 单行文档：每条线都指向那一行
        assert!(lines.iter().all(|l| l.color == Some(0x00ff00)));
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
