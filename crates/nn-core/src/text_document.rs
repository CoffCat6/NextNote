//! 文档模型：全文 Rope + 行坐标（移植自 nextmd nmd-core/document.rs 的通用骨架，
//! 剥离 Markdown 块映射——nextnote 是行式编辑器，块概念不存在）。
//!
//! 坐标约定（继承 nextmd，CJK/emoji 已过完整测试，勿改动语义）：
//! * 唯一坐标 = 全局**字节偏移**；行列只是派生转换。
//! * 列按**字符数**计（非字节、非可视列；可视列在渲染层处理 Tab 宽度）。
//! * 内存中文本统一 LF（见 `line_ending`，IO 边界还原）。
//! * 字符边界由调用方保证（光标移动一律走字素/字符 API）。

use std::ops::Range;

use ropey::Rope;

/// 单次编辑的波及信息（渲染层维护视觉行缓存、增量高亮区间用）。
///
/// 行区间为**该编辑完成后的坐标**；多次编辑按应用顺序消费，渲染层
/// 逐条 splice + 重算即可与文档状态保持一致。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EditRecord {
    /// 编辑点（后置坐标）。
    pub offset: usize,
    /// 字节数变化（插入为正、删除为负）。
    pub byte_delta: isize,
    /// 行数变化（插入新行为正、删除为负）。
    pub line_delta: isize,
    /// 波及的首行（后置坐标）。
    pub first_line: usize,
    /// 波及的末行（含）。
    pub last_line: usize,
}

/// 消费一次编辑日志（`TextDocument::take_edit_log`）。
#[derive(Debug, Clone, Default)]
pub struct EditLog {
    pub records: Vec<EditRecord>,
    /// 日志溢出（批量编辑超上限）：调用方须全量重算派生缓存。
    pub overflow: bool,
}

/// 编辑日志上限（超限置 overflow，防批量替换撑爆内存）。
const EDIT_LOG_CAP: usize = 4096;

/// 文档：全文文本（Rope 为唯一事实源）+ 编辑代次 + 编辑日志。
#[derive(Debug, Clone)]
pub struct TextDocument {
    text: Rope,
    /// 全局编辑代次：每次 insert/delete +1。渲染层据此重建
    /// 行高表/高亮缓存等派生缓存（O(1) 脏检测）。
    edit_epoch: u64,
    /// 字数缓存（不含空白；insert/delete 增量维护）。
    char_count: usize,
    /// 字符总数（Unicode 标量，含空白；insert/delete 增量维护）。
    scalar_count: usize,
    /// 词数（按空白切分；insert/delete 按边界字符增量维护）。
    word_count: usize,
    /// 编辑日志（渲染层 take 后清空）。
    edit_log: Vec<EditRecord>,
    edit_log_overflow: bool,
}

/// 统计一段文本的「词起始」次数（空白 → 非空白 的跃迁数）。
///
/// `in_word` 是紧邻前一个字符是否为非空白；返回 (跃迁数, 段尾是否在词内)。
fn count_word_starts(text: &str, mut in_word: bool) -> (usize, bool) {
    let mut starts = 0usize;
    for c in text.chars() {
        if c.is_whitespace() {
            in_word = false;
        } else if !in_word {
            starts += 1;
            in_word = true;
        }
    }
    (starts, in_word)
}

/// 一段被替换文本 `region` 在 `prev` / `next` 两侧上下文下贡献的词数。
///
/// `prev` 是紧邻 region 之前的字符，`next` 是紧邻之后的字符（可空：文档边界）。
/// 词 = 连续的空白分隔串；这里只数「由空白或文档起点进入非空白」的次数。
fn count_words_in_context(prev: Option<char>, region: &str, next: Option<char>) -> usize {
    let in_word = prev.is_some_and(|c| !c.is_whitespace());
    let (starts, ends_in_word) = count_word_starts(region, in_word);
    let enters_at_next = next.is_some_and(|c| !c.is_whitespace()) && !ends_in_word;
    starts + usize::from(enters_at_next)
}

impl Default for TextDocument {
    fn default() -> Self {
        Self::new("")
    }
}

impl TextDocument {
    /// 从文本构建文档（内存模型为 LF，调用方在 IO 边界先 `normalize_to_lf`）。
    pub fn new(source: &str) -> Self {
        let char_count = source.chars().filter(|c| !c.is_whitespace()).count();
        let scalar_count = source.chars().count();
        let (word_count, _) = count_word_starts(source, false);
        Self {
            text: Rope::from_str(source),
            edit_epoch: 0,
            char_count,
            scalar_count,
            word_count,
            edit_log: Vec::new(),
            edit_log_overflow: false,
        }
    }

    /// 全文文本。
    pub fn text(&self) -> String {
        self.text.to_string()
    }

    /// 按 Rope 内部块切分迭代文本（不复制全文；大文档搜索用）。
    pub fn text_chunks(&self) -> impl Iterator<Item = &str> {
        self.text.chunks()
    }

    /// 字数（不含空白字符；insert/delete 增量维护）。
    pub fn char_count(&self) -> usize {
        self.char_count
    }

    /// 字符总数（Unicode 标量，含空白；状态栏「字数」显示用）。
    pub fn scalar_count(&self) -> usize {
        self.scalar_count
    }

    /// 词数（按空白切分；insert/delete 增量维护）。
    pub fn word_count(&self) -> usize {
        self.word_count
    }

    /// 紧邻 `byte_offset` 之前的字符（文档起点返回 None）。
    fn char_before(&self, byte_offset: usize) -> Option<char> {
        let char_idx = self.text.byte_to_char(self.clamp_byte(byte_offset));
        char_idx.checked_sub(1).and_then(|i| self.text.get_char(i))
    }

    /// `byte_offset` 处的字符（文档末尾或越界返回 None）。
    fn char_at(&self, byte_offset: usize) -> Option<char> {
        let byte_offset = self.clamp_byte(byte_offset);
        if byte_offset >= self.text.len_bytes() {
            return None;
        }
        self.text.get_char(self.text.byte_to_char(byte_offset))
    }

    /// 插入 / 删除对词数的变化量：`region` 被 `next` 一侧上下文包围时，
    /// 用「新内容贡献 - 旧内容贡献」计算，保证边界合并（如把 `a b` 合并成 `ab`）正确。
    fn word_delta(prev: Option<char>, old: &str, new: &str, next: Option<char>) -> isize {
        count_words_in_context(prev, new, next) as isize
            - count_words_in_context(prev, old, next) as isize
    }

    /// 全局编辑代次（每次 insert/delete +1；渲染层脏检测用）。
    pub fn edit_epoch(&self) -> u64 {
        self.edit_epoch
    }

    /// 取走编辑日志（渲染层在每帧渲染开头消费一次）。
    pub fn take_edit_log(&mut self) -> EditLog {
        EditLog {
            records: std::mem::take(&mut self.edit_log),
            overflow: std::mem::replace(&mut self.edit_log_overflow, false),
        }
    }

    /// 记录一次编辑的波及信息（行区间为后置坐标）。
    fn push_edit_record(&mut self, record: EditRecord) {
        if self.edit_log.len() >= EDIT_LOG_CAP {
            self.edit_log.clear();
            self.edit_log_overflow = true;
            return;
        }
        self.edit_log.push(record);
    }

    pub fn len_bytes(&self) -> usize {
        self.text.len_bytes()
    }

    pub fn is_empty(&self) -> bool {
        self.text.len_bytes() == 0
    }

    // ---- 文本访问 ----

    /// 把任意字节偏移钳到 `[0, len]`，并对齐到字符边界。
    ///
    /// 防御性设计：编辑命令、IME 协议、撤销恢复都可能产出陈旧或越界偏移，
    /// 而 ropey 的 `byte_to_char` **越界即 panic**（非边界则静默容忍）。
    /// 所有对外偏移入口都经过本函数，使越界成为"落到文档边缘"而不是崩溃。
    ///
    /// 对齐方式：`byte → char → byte` 往返。ropey 的 `byte_to_char` 对
    /// 非边界返回所在字符的索引，`char_to_byte` 返回该字符的真实起点，
    /// 因此往返结果落在字符起点（向下对齐）。
    fn clamp_byte(&self, offset: usize) -> usize {
        let len = self.text.len_bytes();
        let offset = offset.min(len);
        if offset == 0 || offset == len {
            return offset;
        }
        self.text.char_to_byte(self.text.byte_to_char(offset))
    }

    /// 该字节偏移是否落在字符边界上（或等于文档长度）。
    pub fn is_char_boundary(&self, offset: usize) -> bool {
        let len = self.text.len_bytes();
        if offset == 0 || offset == len {
            return offset <= len;
        }
        if offset > len {
            return false;
        }
        self.text.char_to_byte(self.text.byte_to_char(offset)) == offset
    }

    /// 全文文本切片（字节区间；越界自动钳制，非字符边界自动对齐）。
    ///
    /// 区间两端都向上对齐到字符边界；若对齐后 start > end，返回空串。
    pub fn text_slice(&self, range: Range<usize>) -> String {
        let lo = range.start.min(range.end);
        let hi = range.end.max(range.start);
        let start = self.clamp_byte(lo);
        // end 向上对齐：若 hi 落在字符内部，含入整个字符
        let end = if hi >= self.text.len_bytes() {
            self.text.len_bytes()
        } else {
            let c = self.text.byte_to_char(hi);
            let boundary = self.text.char_to_byte(c);
            if boundary == hi {
                boundary
            } else {
                self.text.char_to_byte(c + 1)
            }
        }
        .max(start);
        self.text
            .slice(self.text.byte_to_char(start)..self.text.byte_to_char(end))
            .to_string()
    }

    /// 从字节偏移 `start` 起取至多 `max_chars` 个字符（字符安全；
    /// start 须落在字符边界）。
    pub fn text_after(&self, start: usize, max_chars: usize) -> String {
        let start_char = self.text.byte_to_char(self.clamp_byte(start));
        let end_char = (start_char + max_chars).min(self.text.len_chars());
        self.text.slice(start_char..end_char).to_string()
    }

    // ---- 行访问（光标行级移动的基础） ----

    /// offset 所在行号（0 起；越界钳到文档末尾）。
    ///
    /// 注意 `offset == len_bytes()` 是合法输入（光标停在文档最末），
    /// ropey 的 `byte_to_line(len)` 返回最后一个行号，不能预先减 1。
    pub fn line_of(&self, offset: usize) -> usize {
        let offset = self.clamp_byte(offset);
        self.text.byte_to_line(offset)
    }

    /// 行首字节偏移（行号越界钳到末行）。
    pub fn line_start(&self, line: usize) -> usize {
        self.text
            .line_to_byte(line.min(self.text.len_lines().saturating_sub(1)))
    }

    /// 行内容结束偏移（不含换行符）。全文末尾没有换行时即 len。
    pub fn line_end(&self, line: usize) -> usize {
        let line = line.min(self.text.len_lines().saturating_sub(1));
        // ropey 的 line_to_byte 允许 line == len_lines()（返回 len），故 +1 安全
        let next_start = self.text.line_to_byte(line + 1);
        let mut end = next_start;
        while end > self.text.line_to_byte(line) {
            let prev = end - 1;
            match self.text.byte(prev) {
                b'\n' | b'\r' => end = prev,
                _ => break,
            }
        }
        end
    }

    /// 总行数（≥ 1）。
    pub fn line_count(&self) -> usize {
        self.text.len_lines()
    }

    /// 行内列（字符数；越界钳到行尾）。
    pub fn col_of(&self, offset: usize) -> usize {
        let offset = self.clamp_byte(offset);
        let line = self.line_of(offset);
        self.text_slice(self.line_start(line)..offset)
            .chars()
            .count()
    }

    /// 行首 + 列（字符数）→ 全局偏移；列超出行宽时钳到行尾。
    pub fn offset_at_col(&self, line: usize, col: usize) -> usize {
        let start = self.line_start(line);
        let end = self.line_end(line);
        for (seen, (index, _)) in self.text_slice(start..end).char_indices().enumerate() {
            if seen == col {
                return start + index;
            }
        }
        end
    }

    // ---- 编辑（全局字节偏移；字符边界由调用方保证） ----

    /// 在 offset 处插入文本，返回插入的结束偏移。
    pub fn insert(&mut self, offset: usize, text: &str) -> usize {
        let offset = self.clamp_byte(offset);
        self.edit_epoch += 1;
        self.char_count += text.chars().filter(|c| !c.is_whitespace()).count();
        self.scalar_count += text.chars().count();
        let prev = self.char_before(offset);
        let next = self.char_at(offset);
        let delta = Self::word_delta(prev, "", text, next);
        self.word_count = (self.word_count as isize + delta).max(0) as usize;
        let char_offset = self.text.byte_to_char(offset);
        self.text.insert(char_offset, text);
        let line_delta = text.matches('\n').count() as isize;
        let end = offset + text.len();
        self.push_edit_record(EditRecord {
            offset,
            byte_delta: text.len() as isize,
            line_delta,
            first_line: self.text.byte_to_line(offset),
            last_line: self.text.byte_to_line(end),
        });
        end
    }

    /// 删除字节区间，返回被删除的文本（供事务记录逆操作）。
    pub fn delete(&mut self, range: Range<usize>) -> String {
        let start = self.clamp_byte(range.start.min(range.end));
        let end = self.clamp_byte(range.end.max(range.start));
        let range = start..end;
        self.edit_epoch += 1;
        let removed = self.text_slice(range.clone());
        self.char_count = self
            .char_count
            .saturating_sub(removed.chars().filter(|c| !c.is_whitespace()).count());
        self.scalar_count = self.scalar_count.saturating_sub(removed.chars().count());
        let prev = self.char_before(range.start);
        let next = self.char_at(range.end);
        let delta = Self::word_delta(prev, &removed, "", next);
        self.word_count = (self.word_count as isize + delta).max(0) as usize;
        let start = self.text.byte_to_char(range.start);
        let end = self.text.byte_to_char(range.end);
        self.text.remove(start..end);
        let line_delta = -(removed.matches('\n').count() as isize);
        let start_line = self.text.byte_to_line(range.start.min(self.len_bytes()));
        self.push_edit_record(EditRecord {
            offset: range.start,
            byte_delta: -(removed.len() as isize),
            line_delta,
            first_line: start_line,
            last_line: start_line,
        });
        removed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_and_roundtrip() {
        let source = "第一行\n第二行\n第三行";
        let doc = TextDocument::new(source);
        assert_eq!(doc.text(), source);
        assert_eq!(doc.line_count(), 3);
        assert!(!doc.is_empty());
    }

    #[test]
    fn line_navigation_helpers() {
        let doc = TextDocument::new("第一行\n第二行");
        assert_eq!(doc.line_count(), 2);
        assert_eq!(doc.line_of(4), 0);
        assert_eq!(doc.line_of(5), 0); // 字节 5 在"一"字中间，仍在第 0 行
        assert_eq!(doc.line_of(10), 1);
        assert_eq!(doc.line_end(0), 9); // "第一行" = 9 字节
        assert_eq!(doc.col_of(13), 1); // 第(10..13) 之后 = 1 字符
        assert_eq!(doc.offset_at_col(1, 1), 13);
        assert_eq!(doc.offset_at_col(1, 99), doc.line_end(1));
    }

    #[test]
    fn insert_returns_end_offset_and_records_log() {
        let mut doc = TextDocument::new("你好世界");
        let end = doc.insert(12, "\n新行");
        assert_eq!(end, 12 + 2 + 5);
        assert_eq!(doc.text(), "你好世界\n新行");
        let log = doc.take_edit_log();
        assert_eq!(log.records.len(), 1);
        assert_eq!(log.records[0].line_delta, 1);
        assert_eq!(log.records[0].first_line, 0);
        assert_eq!(log.records[0].last_line, 1);
    }

    #[test]
    fn delete_returns_removed_text_and_records_log() {
        let mut doc = TextDocument::new("甲段\n\n乙段\n\n丙段");
        let removed = doc.delete(0..doc.len_bytes());
        assert_eq!(removed, "甲段\n\n乙段\n\n丙段");
        assert!(doc.is_empty());
        // 全清编辑必须进 EditLog，否则渲染层增量行缓存会静默漏掉
        let log = doc.take_edit_log();
        assert_eq!(log.records.len(), 1);
        assert!(log.records[0].line_delta < 0);
        assert_eq!(log.records[0].first_line, 0);
        assert_eq!(log.records[0].last_line, 0);
    }

    #[test]
    fn insert_into_empty_document() {
        let mut doc = TextDocument::default();
        assert!(doc.is_empty());
        doc.insert(0, "hello");
        assert_eq!(doc.text(), "hello");
        let log = doc.take_edit_log();
        assert_eq!(log.records.len(), 1);
    }

    #[test]
    fn edit_epoch_and_char_count_are_incremental() {
        let mut doc = TextDocument::new("甲乙丙");
        let epoch0 = doc.edit_epoch();
        assert_eq!(doc.char_count(), 3);
        doc.insert(9, "丁戊"); // +2 字
        assert_eq!(doc.edit_epoch(), epoch0 + 1);
        assert_eq!(doc.char_count(), 5);
        doc.delete(0..3); // 删 "甲"
        assert_eq!(doc.char_count(), 4);
        doc.insert(0, "  \n"); // 仅空白：字数不变
        assert_eq!(doc.char_count(), 4);
        // 缓存值与全文重扫一致
        let expected = doc.text().chars().filter(|c| !c.is_whitespace()).count();
        assert_eq!(doc.char_count(), expected);
    }

    /// 字符总数（含空白）与词数按 insert/delete 增量维护，与全量重算一致。
    #[test]
    fn scalar_and_word_counts_are_incremental() {
        let mut doc = TextDocument::new("hello world");
        assert_eq!(doc.scalar_count(), 11);
        assert_eq!(doc.word_count(), 2);

        // 空白处插入一个词
        doc.insert(5, " big");
        assert_eq!(doc.text(), "hello big world");
        assert_eq!(doc.scalar_count(), 15);
        assert_eq!(doc.word_count(), 3);

        // 删除空白 + 词的一部分：'big ' 移除后 'hello' 与 'world' 分隔不变
        let removed = doc.delete(5..9);
        assert_eq!(removed, " big");
        assert_eq!(doc.text(), "hello world");
        assert_eq!(doc.word_count(), 2);

        // 删除中间空格使两个词合并
        doc.delete(5..6);
        assert_eq!(doc.text(), "helloworld");
        assert_eq!(doc.word_count(), 1);

        // 中文按空白切分：无空白则算 1 个词
        let mut zh = TextDocument::new("你好世界");
        assert_eq!(zh.word_count(), 1);
        zh.insert(12, " 再见");
        assert_eq!(zh.word_count(), 2);
        // 「你好世界」4 + 空格 1 + 「再见」2 = 7 个字符
        assert_eq!(zh.scalar_count(), 7);

        // 全删归零
        let len = zh.len_bytes();
        zh.delete(0..len);
        assert_eq!(zh.word_count(), 0);
        assert_eq!(zh.scalar_count(), 0);

        // 反复随机编辑后与全量重算比对
        let mut d = TextDocument::new("alpha beta gamma\ndelta");
        d.insert(5, "  ");
        d.insert(d.len_bytes(), " epsilon");
        d.delete(0..6);
        let text = d.text();
        assert_eq!(d.scalar_count(), text.chars().count());
        assert_eq!(
            d.word_count(),
            text.split_whitespace().count(),
            "词数应与 split_whitespace 一致：{text:?}"
        );
    }

    /// 越界偏移不得 panic（IME 协议 / 撤销恢复 / 陈旧选区都可能产出）。
    #[test]
    fn out_of_bounds_offsets_are_clamped_not_panicking() {
        let mut doc = TextDocument::new("你好世界");
        let len = doc.len_bytes(); // 12
        // 读取类
        assert_eq!(doc.text_slice(0..len + 100), "你好世界");
        assert_eq!(doc.text_slice(len + 50..len + 100), "");
        assert_eq!(doc.line_of(len + 999), 0);
        assert_eq!(doc.line_start(999), 0);
        assert_eq!(doc.line_end(999), len);
        assert_eq!(doc.col_of(len + 999), 4);
        // line 999 钳到末行，列 3 = 该行第 4 个字符起点（"你"(0) "好"(3) "世"(6) "界"(9)）
        assert_eq!(doc.offset_at_col(999, 3), 9);
        assert_eq!(doc.offset_at_col(999, 99), len);
        assert_eq!(doc.text_after(len + 999, 10), "");
        // 变更类
        assert_eq!(doc.insert(len + 999, "尾"), len + 3);
        assert_eq!(doc.text(), "你好世界尾");
        assert_eq!(doc.delete(len..len + 999), "尾");
        assert_eq!(doc.text(), "你好世界");
    }

    /// 非字符边界（落在多字节字符中间）自动对齐，不得 panic。
    #[test]
    fn non_char_boundary_offsets_are_aligned() {
        let mut doc = TextDocument::new("中文"); // 每字 3 字节
        // 字节 1 落在"中"内部
        assert_eq!(doc.text_slice(0..1), "中");
        assert_eq!(doc.line_of(1), 0);
        // 插入点落在字符内部 → 向下对齐到该字符起点（不切断字符）
        doc.insert(1, "X");
        assert_eq!(doc.text(), "X中文");
    }

    #[test]
    fn text_after_is_char_safe() {
        let doc = TextDocument::new("中文abc\n后面");
        // 从"中"（字节 0）起取 4 个字符
        assert_eq!(doc.text_after(0, 4), "中文ab");
        assert_eq!(doc.text_after(6, 10), "abc\n后面");
    }
}
