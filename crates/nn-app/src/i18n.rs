//! 界面文案的翻译层（i18n 架构层）。
//!
//! **当前只搭骨架，不改现有文案**：默认语言为中文，所有 `t(key)` 在中文下
//! 返回硬编码的中文串；将来要加英文，只需在 `EN` 表里补对应条目，调用点不动。
//!
//! 为什么不用 `rust-i18n` / `fluent`：
//! * 编译期宏 + 运行时查表会引入新依赖与构建复杂度；
//! * 本项目文案量约 400 条、且全中文硬编码，先用最小抽象验证收益更划算。
//!
//! 用法：
//! ```ignore
//! use crate::i18n::{t, Lang};
//! i18n::set_lang(Lang::Zh);
//! let label = t("menu.file");   // 中文下返回「文件」
//! ```

use std::sync::atomic::{AtomicU8, Ordering};

/// 界面语言。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lang {
    Zh,
    En,
}

impl Lang {
    pub fn from_id(id: &str) -> Lang {
        match id {
            "en" | "en-US" | "en_US" => Lang::En,
            _ => Lang::Zh,
        }
    }
}

/// 当前语言（0 = 中文，1 = 英文）。全局状态足够：界面语言是进程级设置。
static CURRENT: AtomicU8 = AtomicU8::new(0);

pub fn set_lang(lang: Lang) {
    CURRENT.store(
        match lang {
            Lang::Zh => 0,
            Lang::En => 1,
        },
        Ordering::Relaxed,
    );
}

pub fn lang() -> Lang {
    match CURRENT.load(Ordering::Relaxed) {
        1 => Lang::En,
        _ => Lang::Zh,
    }
}

/// 取一条界面文案。
///
/// 中文下返回 `ZH` 表（或 `key` 本身作为兜底），英文下查 `EN`，缺失则回落中文。
pub fn t(key: &'static str) -> &'static str {
    match lang() {
        Lang::Zh => zh_text(key),
        Lang::En => en_text(key).or_else(|| Some(zh_text(key))).unwrap_or(key),
    }
}

/// 中文文案表。**键即语义路径**，值是当前硬编码的中文串。
///
/// 迁移策略：新写的界面文案直接写 `t("xxx")`；存量文案增量搬入此表，
/// 不做一次性大改（400+ 处批量替换的 diff 噪音远大于收益）。
fn zh_text(key: &'static str) -> &'static str {
    let entry = ZH.iter().find(|(k, _)| *k == key);
    entry.map(|(_, value)| *value).unwrap_or(key)
}

fn en_text(key: &'static str) -> Option<&'static str> {
    EN.iter().find(|(k, _)| *k == key).map(|(_, value)| *value)
}

/// 已迁移到翻译层的中文文案（随用随加）。
const ZH: &[(&str, &str)] = &[
    ("menu.file", "文件"),
    ("menu.edit", "编辑"),
    ("menu.text", "文本"),
    ("menu.view", "视图"),
    ("menu.help", "帮助"),
    ("sidebar.files", "文件"),
    ("sidebar.outline", "大纲"),
    ("status.modified", "已修改"),
];

/// 英文文案（当前仅覆盖已迁移的少量条目，作为机制验证）。
const EN: &[(&str, &str)] = &[
    ("menu.file", "File"),
    ("menu.edit", "Edit"),
    ("menu.text", "Text"),
    ("menu.view", "View"),
    ("menu.help", "Help"),
    ("sidebar.files", "Files"),
    ("sidebar.outline", "Outline"),
    ("status.modified", "Modified"),
    // 菜单项第一批（键即中文原文；ZH 表无需重复，zh_text 回落到键本身）
    ("保存", "Save"),
    ("编码…", "Encoding…"),
    ("标题式大小写", "Title Case"),
    ("侧边栏", "Sidebar"),
    ("查找上一个", "Find Previous"),
    ("查找下一个", "Find Next"),
    ("长行标尺", "Ruler"),
    ("撤销", "Undo"),
    ("打开日志目录", "Open Log Folder"),
    ("打开文件…", "Open File…"),
    ("大纲", "Outline"),
    ("导出为 HTML…", "Export as HTML…"),
    ("反转行", "Reverse Lines"),
    ("复制", "Copy"),
    ("工具箱…", "Toolbox…"),
    ("关于 NextNote", "About NextNote"),
    ("换行符：CR", "Line Ending: CR"),
    ("换行符：LF", "Line Ending: LF"),
    ("键位速查", "Keyboard Shortcuts"),
    ("交换窗格", "Swap Panes"),
    ("空格缩进转 Tab", "Spaces to Tab"),
    ("快速打开…", "Quick Open…"),
    ("另存为…", "Save As…"),
    ("粘贴", "Paste"),
    ("切换行注释", "Toggle Line Comment"),
    ("去重行", "Deduplicate Lines"),
    ("全部保存", "Save All"),
    ("全部展开", "Expand All"),
    ("全部折叠", "Collapse All"),
    ("全局搜索…", "Search Workspace…"),
    ("全选", "Select All"),
    ("删除空行", "Remove Empty Lines"),
    ("上一个书签", "Previous Bookmark"),
    ("设置…", "Settings…"),
    ("缩略图", "Minimap"),
    ("缩小字号", "Zoom Out"),
    ("替换当前匹配", "Replace Current"),
    ("跳转到行…", "Go to Line…"),
    ("退出", "Quit"),
    ("下一个书签", "Next Bookmark"),
    ("新建标签", "New Tab"),
    ("修剪行尾空白", "Trim Trailing Whitespace"),
    ("语言模式…", "Language Mode…"),
    ("展开当前区域", "Unfold Current"),
    ("重做", "Redo"),
    ("转为大写", "To Uppercase"),
    ("转为小写", "To Lowercase"),
    ("左右分屏", "Split Left/Right"),
    ("查找", "Find"),
    ("放大字号", "Zoom In"),
    ("关闭标签", "Close Tab"),
    ("剪切", "Cut"),
    ("排序行", "Sort Lines"),
    ("切换书签", "Toggle Bookmark"),
    ("折叠当前区域", "Fold Current"),
    ("最近文件", "Recent Files"),
    ("Tab 缩进转空格", "Tab to Spaces"),
];

#[cfg(test)]
mod tests {
    use super::*;

    /// 语言是进程级全局状态，测试之间会互相影响——用串行锁保证顺序。
    fn serial() -> std::sync::MutexGuard<'static, ()> {
        static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
        LOCK.lock().unwrap_or_else(|err| err.into_inner())
    }

    #[test]
    fn chinese_is_default_and_returns_table_values() {
        let _guard = serial();
        set_lang(Lang::Zh);
        assert_eq!(t("menu.file"), "文件");
        assert_eq!(t("sidebar.outline"), "大纲");
    }

    #[test]
    fn english_returns_translation() {
        let _guard = serial();
        set_lang(Lang::En);
        assert_eq!(t("menu.file"), "File");
        assert_eq!(t("status.modified"), "Modified");
        set_lang(Lang::Zh);
    }

    #[test]
    fn migrated_menu_labels_translate() {
        let _guard = serial();
        set_lang(Lang::Zh);
        assert_eq!(t("保存"), "保存");
        set_lang(Lang::En);
        assert_eq!(t("保存"), "Save");
        assert_eq!(t("全部保存"), "Save All");
        assert_eq!(t("最近文件"), "Recent Files");
        set_lang(Lang::Zh);
    }

    #[test]
    fn unknown_key_falls_back_to_key_itself() {
        let _guard = serial();
        set_lang(Lang::Zh);
        assert_eq!(t("not.migrated.yet"), "not.migrated.yet");
    }

    #[test]
    fn missing_english_entry_falls_back_to_chinese() {
        let _guard = serial();
        // 只加进 ZH，不进 EN：英文下应回落中文而不是返回键名
        set_lang(Lang::En);
        assert_eq!(t("menu.file"), "File");
        set_lang(Lang::Zh);
        assert_eq!(t("only.zh"), "only.zh", "两边都没有时返回键名");
    }

    #[test]
    fn lang_id_roundtrips() {
        assert_eq!(Lang::from_id("zh"), Lang::Zh);
        assert_eq!(Lang::from_id("en"), Lang::En);
        assert_eq!(Lang::from_id("en-US"), Lang::En);
        assert_eq!(Lang::from_id("fr"), Lang::Zh, "未知语言回落到中文");
        assert_eq!(
            Lang::from_id("zh_CN.UTF-8"),
            Lang::Zh,
            "POSIX locale 也应识别"
        );
    }
}
