//! Git 合并冲突标记解析（纯逻辑）：识别 `<<<<<<< / ======= / >>>>>>>` 区块，
//! 给出整块与「ours / theirs」两侧的字节区间，供编辑器接受某一侧。

use std::ops::Range;

/// 一个冲突区块。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConflictRegion {
    /// 整块区间（`<<<<<<<` 行首到 `>>>>>>>` 行尾）。
    pub start: usize,
    pub end: usize,
    /// 当前分支（ours）内容区间。
    pub ours: Range<usize>,
    /// 传入分支（theirs）内容区间。
    pub theirs: Range<usize>,
}

/// 扫描文本中的全部冲突区块（按出现顺序）。
pub fn conflict_regions(text: &str) -> Vec<ConflictRegion> {
    let mut regions = Vec::new();
    let len = text.len();
    let mut i = 0usize;
    while i < len {
        let line_start = i;
        let line_end = text[line_start..]
            .find('\n')
            .map(|p| line_start + p)
            .unwrap_or(len);
        let line = &text[line_start..line_end];
        if line.starts_with("<<<<<<<") {
            let ours_start = (line_end + 1).min(len);
            let mut j = ours_start;
            let mut ours_end: Option<usize> = None;
            let mut theirs_start: Option<usize> = None;
            let mut theirs_end: Option<usize> = None;
            let mut region_end: Option<usize> = None;
            while j < len {
                let ls = j;
                let le = text[ls..].find('\n').map(|p| ls + p).unwrap_or(len);
                let cur = &text[ls..le];
                if cur.starts_with("=======") {
                    ours_end = Some(ls);
                    theirs_start = Some((le + 1).min(len));
                } else if cur.starts_with(">>>>>>>") {
                    theirs_end = Some(ls);
                    region_end = Some((le + 1).min(len));
                    break;
                }
                j = if le < len { le + 1 } else { len };
            }
            if let (Some(oe), Some(ts), Some(te), Some(re)) =
                (ours_end, theirs_start, theirs_end, region_end)
            {
                regions.push(ConflictRegion {
                    start: line_start,
                    end: re,
                    ours: ours_start..oe,
                    theirs: ts..te,
                });
                i = re;
                continue;
            }
        }
        i = if line_end < len { line_end + 1 } else { len };
    }
    regions
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ours_and_theirs_ranges() {
        let text = "a\n<<<<<<< HEAD\nours1\nours2\n=======\ntheirs1\n>>>>>>> branch\nb\n";
        let regions = conflict_regions(text);
        assert_eq!(regions.len(), 1);
        let r = &regions[0];
        assert_eq!(&text[r.ours.clone()], "ours1\nours2\n");
        assert_eq!(&text[r.theirs.clone()], "theirs1\n");
        assert!(text[r.start..r.end].starts_with("<<<<<<<"));
        assert!(text[r.start..r.end].contains(">>>>>>>"));
    }

    #[test]
    fn parses_multiple_regions() {
        let text =
            "<<<<<<< a\nx\n=======\ny\n>>>>>>> b\nmid\n<<<<<<< a\np\n=======\nq\n>>>>>>> b\n";
        let regions = conflict_regions(text);
        assert_eq!(regions.len(), 2);
        assert_eq!(&text[regions[0].ours.clone()], "x\n");
        assert_eq!(&text[regions[1].theirs.clone()], "q\n");
    }

    #[test]
    fn no_markers_yields_empty() {
        assert!(conflict_regions("plain text\nno conflicts\n").is_empty());
    }

    #[test]
    fn unterminated_marker_yields_empty() {
        // 缺少 >>>>>>> 结束行：不产出区块（避免误删半截内容）。
        assert!(conflict_regions("<<<<<<< a\nx\n=======\ny\n").is_empty());
    }
}
