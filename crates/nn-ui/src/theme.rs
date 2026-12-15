//! 主题系统（多主题注册表 + 亮暗跟随系统）。
//!
//! 主题 = 一组语义色 token，组件只引用 token 不硬编码。
//! 分层原则：
//! - `bg`: 主编辑画布底色（亮色纸张纯白 `#ffffff`，暗色护眼深岩灰 `#1b1d26`）
//! - `surface`: 外围面板 / 顶栏 / 侧栏 / 菜单底色（与 `bg` 拉开微弱层次）
//! - `body_bg`: 控件 / 悬浮态 / 输入框 / 徽章底色（在 `surface` 与 `bg` 上均保持清晰区分）
//! - `code_bg`: 代码块专属浅/深色卡片底色
//! - 带透明度后缀的 token（`selection` / `search_match*` / `accent_bar` /
//!   `muted_bar` / `mark_bg` / `control_bg` / `modal_backdrop`）均采用
//!   `0xRRGGBBAA` 格式，**必须经 `gpui::rgba()` 使用**。

use gpui::WindowAppearance;

// ---- 视觉统一 token（跨 crate 共用；调用点不得再写裸魔法数）----
/// 圆角：圆点 / 滑块。
pub const RADIUS_DOT: f32 = 2.0;
/// 圆角：列表行 / 菜单条目 / chip / 小按钮 / 输入框。
pub const RADIUS_ROW: f32 = 4.0;
/// 圆角：上下文菜单 / 浮层小卡片。
pub const RADIUS_MENU: f32 = 6.0;
/// 圆角：模态与浮层卡片（唯一模态档）。
pub const RADIUS_CARD: f32 = 8.0;
/// 圆角：关于页大徽标等唯一 hero 特例，其余场景禁用。
pub const RADIUS_HERO: f32 = 12.0;

/// 字号：快捷键 / chip / 弱提示。
pub const FS_CAPTION: f32 = 10.0;
/// 字号：空态 / 分区标题 / 面板正文 / 警示文案。
pub const FS_LABEL: f32 = 11.0;
/// 字号：列表主文本 / 菜单条目 / 按钮。
pub const FS_BODY: f32 = 12.0;
/// 字号：列表强调文本（仅历史提交主题）。
pub const FS_EMPHASIS: f32 = 13.0;
/// 字号：模态标题 / 关闭 ×。
pub const FS_TITLE: f32 = 14.0;
/// 字号：面板内紧凑输入框（TextInput compact 档）。
pub const FS_COMPACT: f32 = 13.0;
/// 字号：关于页标题（唯一大字号）。
pub const FS_HERO: f32 = 20.0;

/// 横条高度：面包屑 / 状态栏。
pub const BAR_THIN: f32 = 22.0;
/// 横条高度：菜单栏 / 文件树头部。
pub const BAR_HEADER: f32 = 28.0;
/// 横条高度：标签条。
pub const BAR_TAB: f32 = 32.0;

/// 结果类浮层距窗口顶部的对齐距离。
pub const MODAL_TOP: f32 = 64.0;
/// 上下文菜单统一宽度。
pub const MENU_W: f32 = 200.0;
/// 菜单 / 列表行高。
pub const ROW_H: f32 = 26.0;
/// 图标按钮边长。
pub const ICON_BTN: f32 = 22.0;

/// 实心强调色按钮上的前景色：按对比度在白 / 近黑之间取更高者。
///
/// 亮色族的强调色偏浅，直接写主题 `bg` 会对比不足（如 Rose Pine Dawn
/// 的蓝底白字约 3.1:1），因此按 WCAG 相对亮度就地选择。
pub fn on_accent(accent: u32) -> u32 {
    if contrast_ratio(accent, 0xffffff) >= contrast_ratio(accent, 0x111111) {
        0xffffff
    } else {
        0x111111
    }
}

/// WCAG 相对亮度。
fn relative_luminance(color: u32) -> f32 {
    fn lin(channel: f32) -> f32 {
        if channel <= 0.03928 {
            channel / 12.92
        } else {
            ((channel + 0.055) / 1.055).powf(2.4)
        }
    }
    let r = lin(((color >> 16) & 0xff) as f32 / 255.0);
    let g = lin(((color >> 8) & 0xff) as f32 / 255.0);
    let b = lin((color & 0xff) as f32 / 255.0);
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

/// 两色的 WCAG 对比度（1:1 – 21:1）。
pub fn contrast_ratio(a: u32, b: u32) -> f32 {
    let (la, lb) = (relative_luminance(a), relative_luminance(b));
    let (hi, lo) = if la >= lb { (la, lb) } else { (lb, la) };
    (hi + 0.05) / (lo + 0.05)
}

/// 语义色 token 集。
/// - 纯色 token 为 `0x00RRGGBB`，经 `gpui::rgb()` 使用；
/// - 半透明阴影/遮罩/高亮 token 为 `0xRRGGBBAA`，经 `rgba()` 使用。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Theme {
    /// 主编辑画布与窗口底色（`rgb`）。
    pub bg: u32,
    /// 侧栏、导航栏、浮动菜单底色（`rgb`）。
    pub surface: u32,
    /// 控件、输入框、悬浮按钮背景色（`rgb`）。
    pub body_bg: u32,
    /// 主文字前景色（`rgb`）。
    pub fg: u32,
    /// 弱化文字与占位符颜色（`rgb`）。
    pub muted: u32,
    /// 主题强调色：光标、链接、激活项（`rgb`）。
    pub blue: u32,
    /// 成功色、行内代码（`rgb`）。
    pub green: u32,
    /// 错误 / 警示色（`rgb`）。
    pub red: u32,
    /// 1px 分割线与细边框（`rgb`）。
    pub overlay: u32,
    /// 文本选区半透明背景阴影（`0xRRGGBBAA`，经 `rgba()` 使用）。
    pub selection: u32,
    /// 查找匹配半透明背景高亮（`0xRRGGBBAA`，经 `rgba()` 使用）。
    pub search_match: u32,
    /// 当前查找匹配高亮（`0xRRGGBBAA`，经 `rgba()` 使用）。
    pub search_match_active: u32,
    /// 代码块底色（`rgb`）。
    pub code_bg: u32,
    /// 活动块强调条与未保存标记（`0xRRGGBBAA`，经 `rgba()` 使用）。
    pub accent_bar: u32,
    /// 弱化装饰竖条（引用块、行标记等通用竖条场景）（`0xRRGGBBAA`，经 `rgba()` 使用）。
    pub muted_bar: u32,
    /// 高亮标记半透明荧光底色（`0xRRGGBBAA`，经 `rgba()` 使用）。
    pub mark_bg: u32,
    /// 未激活控件与弱化描边底色（`0xRRGGBBAA`，经 `rgba()` 使用）。
    pub control_bg: u32,
    /// 模态弹窗背景遮罩（`0xRRGGBBAA`，经 `rgba()` 使用）。
    pub modal_backdrop: u32,
    /// 当前行高亮底色（`0xRRGGBBAA`，经 `rgba()` 使用）。
    /// 按主题强调色取低透明度，光标所在逻辑行整行淡染，便于快速定位。
    pub line_highlight: u32,
}

impl Theme {
    /// 判断主题属于暗色族。
    ///
    /// 内置主题以 `THEMES` 注册表的 `dark` 标记为准（按值精确匹配）；
    /// app 层若构造注册表之外的自定义主题，则回退到按 `bg` 相对亮度
    /// 启发式判断（< 0.5 视为暗色）。
    pub fn is_dark(&self) -> bool {
        if let Some(entry) = THEMES.iter().find(|entry| entry.theme == *self) {
            return entry.dark;
        }
        let bg = self.bg;
        let channel = |shift: u32| -> f32 { ((bg >> shift) & 0xff) as f32 / 255.0 };
        let luminance = 0.2126 * channel(16) + 0.7152 * channel(8) + 0.0722 * channel(0);
        luminance < 0.5
    }
}

/// 内置主题条目：`id` 供设置持久化，`dark` 标记亮暗族。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ThemeEntry {
    pub id: &'static str,
    pub name: &'static str,
    pub dark: bool,
    pub theme: Theme,
}

// ---------------------------------------------------------------------------
// 暗色主题（7 套）
// ---------------------------------------------------------------------------

/// 暗色默认（Tokyo Night — 深邃靛蓝低对比刺眼感）。
const TOKYO_NIGHT: Theme = Theme {
    bg: 0x1b1d26,
    surface: 0x14161d,
    body_bg: 0x252836,
    fg: 0xe2e8f0,
    muted: 0x8b949e,
    blue: 0x7aa2f7,
    green: 0x7ee787,
    red: 0xf7768e,
    overlay: 0x2d3242,
    selection: 0x7aa2f740,
    search_match: 0xe0af6840,
    search_match_active: 0x7aa2f768,
    code_bg: 0x12141c,
    accent_bar: 0x7aa2f799,
    muted_bar: 0x6b728088,
    mark_bg: 0xe0af6848,
    control_bg: 0x6b728070,
    line_highlight: 0x7aa2f71c,
    modal_backdrop: 0x00000070,
};

const DRACULA: Theme = Theme {
    bg: 0x282a36,
    surface: 0x21222c,
    body_bg: 0x343746,
    fg: 0xf8f8f2,
    muted: 0x9294b0,
    blue: 0xbd93f9,
    green: 0x50fa7b,
    red: 0xff5555,
    overlay: 0x44475a,
    selection: 0xbd93f944,
    search_match: 0xf1fa8c40,
    search_match_active: 0xbd93f966,
    code_bg: 0x1e1f29,
    accent_bar: 0xbd93f999,
    muted_bar: 0x6272a488,
    mark_bg: 0xf1fa8c55,
    control_bg: 0x6272a066,
    line_highlight: 0xbd93f91c,
    modal_backdrop: 0x00000078,
};

const NORD: Theme = Theme {
    bg: 0x2e3440,
    surface: 0x292e39,
    body_bg: 0x3b4252,
    fg: 0xeceff4,
    muted: 0xa7b1c2,
    blue: 0x88c0d0,
    green: 0xa3be8c,
    red: 0xbf616a,
    overlay: 0x434c5e,
    selection: 0x88c0d040,
    search_match: 0xebcb8b40,
    search_match_active: 0x88c0d066,
    code_bg: 0x272c36,
    accent_bar: 0x88c0d099,
    muted_bar: 0x7b88a188,
    mark_bg: 0xebcb8b4d,
    control_bg: 0x7b88a170,
    line_highlight: 0x88c0d01c,
    modal_backdrop: 0x00000070,
};

const ONE_DARK: Theme = Theme {
    bg: 0x282c34,
    surface: 0x21252b,
    body_bg: 0x3a3f4b,
    fg: 0xd7dae0,
    muted: 0x828997,
    blue: 0x61afef,
    green: 0x98c379,
    red: 0xe06c75,
    overlay: 0x3e4451,
    selection: 0x61afef3d,
    search_match: 0xe5c07b40,
    search_match_active: 0x61afef66,
    code_bg: 0x1e222a,
    accent_bar: 0x61afef99,
    muted_bar: 0x5c637088,
    mark_bg: 0xe5c07b4d,
    control_bg: 0x5c637066,
    line_highlight: 0x61afef1c,
    modal_backdrop: 0x00000070,
};

const GRUVBOX_DARK: Theme = Theme {
    bg: 0x282828,
    surface: 0x1d2021,
    body_bg: 0x3c3836,
    fg: 0xebdbb2,
    muted: 0x928374,
    blue: 0x83a598,
    green: 0xb8bb26,
    red: 0xfb4934,
    overlay: 0x504945,
    selection: 0x83a5983d,
    search_match: 0xfe801940,
    search_match_active: 0x83a59866,
    code_bg: 0x1a1918,
    accent_bar: 0x83a59899,
    muted_bar: 0x92837488,
    mark_bg: 0xfabd2f55,
    control_bg: 0x92837470,
    line_highlight: 0x83a5981e,
    modal_backdrop: 0x00000070,
};

const ROSE_PINE: Theme = Theme {
    bg: 0x191724,
    surface: 0x16141e,
    body_bg: 0x26233a,
    fg: 0xe0def4,
    muted: 0x908caa,
    blue: 0xc4a7e7,
    green: 0x9ccfd8,
    red: 0xeb6f92,
    overlay: 0x403d52,
    selection: 0xc4a7e73d,
    search_match: 0xf6c17740,
    search_match_active: 0xc4a7e766,
    code_bg: 0x121018,
    accent_bar: 0xc4a7e799,
    muted_bar: 0x908caa88,
    mark_bg: 0xf6c17750,
    control_bg: 0x908caa70,
    line_highlight: 0xc4a7e71c,
    modal_backdrop: 0x00000075,
};

const CATPPUCCIN_MOCHA: Theme = Theme {
    bg: 0x1e1e2e,
    surface: 0x181825,
    body_bg: 0x313244,
    fg: 0xcdd6f4,
    muted: 0xa6adc8,
    blue: 0x89b4fa,
    green: 0xa6e3a1,
    red: 0xf38ba8,
    overlay: 0x45475a,
    selection: 0x89b4fa3d,
    search_match: 0xf9e2af40,
    search_match_active: 0x89b4fa66,
    code_bg: 0x11111b,
    accent_bar: 0x89b4fa99,
    muted_bar: 0x9399b288,
    mark_bg: 0xf9e2af55,
    control_bg: 0x9399b270,
    line_highlight: 0x89b4fa1c,
    modal_backdrop: 0x00000075,
};

// ---------------------------------------------------------------------------
// 亮色主题（6 套）
// ---------------------------------------------------------------------------

/// 亮色默认（Crisp Paper — Typora 风格纯净纸张与中性灰工作台）。
const CRISP_PAPER: Theme = Theme {
    bg: 0xffffff,
    surface: 0xf4f5f7,
    body_bg: 0xe6e8ee,
    fg: 0x1f2328,
    muted: 0x5f6770,
    blue: 0x2563eb,
    green: 0x1a7f37,
    red: 0xd1242f,
    overlay: 0xd8dce3,
    selection: 0x2563eb33,
    search_match: 0xf59e0b42,
    search_match_active: 0x2563eb55,
    code_bg: 0xe8e9eb,
    accent_bar: 0x2563eb99,
    muted_bar: 0x8c959f88,
    mark_bg: 0xfef08a8c,
    control_bg: 0x8c959f66,
    line_highlight: 0x2563eb14,
    modal_backdrop: 0x0f172a45,
};

const CATPPUCCIN_LATTE: Theme = Theme {
    bg: 0xeff1f5,
    surface: 0xe6e9ef,
    body_bg: 0xdce0e8,
    fg: 0x4c4f69,
    muted: 0x5f6171,
    blue: 0x1e66f5,
    green: 0x40a02b,
    red: 0xd20f39,
    overlay: 0xccd0da,
    selection: 0x1e66f52e,
    search_match: 0xdf8e1d40,
    search_match_active: 0x1e66f555,
    code_bg: 0xd8dbe1,
    accent_bar: 0x1e66f599,
    muted_bar: 0x8c8fa188,
    mark_bg: 0xdf8e1d59,
    control_bg: 0x8c8fa166,
    line_highlight: 0x1e66f514,
    modal_backdrop: 0x4c4f6940,
};

const SOLARIZED_LIGHT: Theme = Theme {
    bg: 0xfdf6e3,
    surface: 0xeee8d5,
    body_bg: 0xe6e0cd,
    fg: 0x586e75,
    muted: 0x5b6363,
    blue: 0x268bd2,
    green: 0x859900,
    red: 0xdc322f,
    overlay: 0xdcd7c1,
    selection: 0x268bd233,
    search_match: 0xb5890040,
    search_match_active: 0x268bd255,
    code_bg: 0xe0dac7,
    accent_bar: 0x268bd299,
    muted_bar: 0x93a1a188,
    mark_bg: 0xb5890055,
    control_bg: 0x93a1a166,
    line_highlight: 0x268bd214,
    modal_backdrop: 0x07362940,
};

const ONE_LIGHT: Theme = Theme {
    bg: 0xffffff,
    surface: 0xf2f3f5,
    body_bg: 0xe4e6eb,
    fg: 0x383a42,
    muted: 0x646569,
    blue: 0x4078f2,
    green: 0x50a14f,
    red: 0xe45649,
    overlay: 0xdcdfe4,
    selection: 0x4078f233,
    search_match: 0xc1840140,
    search_match_active: 0x4078f255,
    code_bg: 0xe4e5e7,
    accent_bar: 0x4078f299,
    muted_bar: 0xa0a1a788,
    mark_bg: 0xf5e6a88c,
    control_bg: 0xa0a1a766,
    line_highlight: 0x4078f214,
    modal_backdrop: 0x383a4240,
};

const GRUVBOX_LIGHT: Theme = Theme {
    bg: 0xfbf1c7,
    surface: 0xf2e5bc,
    body_bg: 0xe9dcab,
    fg: 0x3c3836,
    muted: 0x695e54,
    blue: 0x076678,
    green: 0x79740e,
    red: 0x9d0006,
    overlay: 0xd5c4a1,
    selection: 0x07667833,
    search_match: 0xb5761440,
    search_match_active: 0x07667855,
    code_bg: 0xe4d7ae,
    accent_bar: 0x07667899,
    muted_bar: 0x7c6f6488,
    mark_bg: 0xfabd2f7a,
    control_bg: 0x7c6f6466,
    line_highlight: 0x07667818,
    modal_backdrop: 0x3c383640,
};

const ROSE_PINE_DAWN: Theme = Theme {
    bg: 0xfffaf3,
    surface: 0xfaf4ed,
    body_bg: 0xf2e9e1,
    fg: 0x575279,
    muted: 0x625c80,
    blue: 0x907aa9,
    green: 0x286983,
    red: 0xb4637a,
    overlay: 0xe5dfcc,
    selection: 0x907aa933,
    search_match: 0xea9d3440,
    search_match_active: 0x907aa955,
    code_bg: 0xece6df,
    accent_bar: 0x907aa999,
    muted_bar: 0x625c8088,
    mark_bg: 0xea9d3455,
    control_bg: 0x625c8066,
    line_highlight: 0x907aa914,
    modal_backdrop: 0x57527940,
};

/// 内置主题注册表（设置窗口下拉的数据源；id 用于持久化，勿改已有 id）。
pub const THEMES: &[ThemeEntry] = &[
    // ---- 暗色族 ----
    ThemeEntry {
        id: "tokyo-night",
        name: "Tokyo Night",
        dark: true,
        theme: TOKYO_NIGHT,
    },
    ThemeEntry {
        id: "catppuccin-mocha",
        name: "Catppuccin Mocha",
        dark: true,
        theme: CATPPUCCIN_MOCHA,
    },
    ThemeEntry {
        id: "dracula",
        name: "Dracula",
        dark: true,
        theme: DRACULA,
    },
    ThemeEntry {
        id: "nord",
        name: "Nord",
        dark: true,
        theme: NORD,
    },
    ThemeEntry {
        id: "one-dark",
        name: "One Dark",
        dark: true,
        theme: ONE_DARK,
    },
    ThemeEntry {
        id: "gruvbox-dark",
        name: "Gruvbox Dark",
        dark: true,
        theme: GRUVBOX_DARK,
    },
    ThemeEntry {
        id: "rose-pine",
        name: "Rosé Pine",
        dark: true,
        theme: ROSE_PINE,
    },
    // ---- 亮色族 ----
    ThemeEntry {
        id: "crisp-paper",
        name: "Crisp Paper",
        dark: false,
        theme: CRISP_PAPER,
    },
    ThemeEntry {
        id: "catppuccin-latte",
        name: "Catppuccin Latte",
        dark: false,
        theme: CATPPUCCIN_LATTE,
    },
    ThemeEntry {
        id: "solarized-light",
        name: "Solarized Light",
        dark: false,
        theme: SOLARIZED_LIGHT,
    },
    ThemeEntry {
        id: "one-light",
        name: "One Light",
        dark: false,
        theme: ONE_LIGHT,
    },
    ThemeEntry {
        id: "gruvbox-light",
        name: "Gruvbox Light",
        dark: false,
        theme: GRUVBOX_LIGHT,
    },
    ThemeEntry {
        id: "rose-pine-dawn",
        name: "Rosé Pine Dawn",
        dark: false,
        theme: ROSE_PINE_DAWN,
    },
];

/// 暗色/亮色族默认主题 id（设置缺省与未知 id 回退）。
pub const DEFAULT_DARK_THEME_ID: &str = "tokyo-night";
pub const DEFAULT_LIGHT_THEME_ID: &str = "crisp-paper";

/// 按持久化 id 查找主题条目。
pub fn theme_by_id(id: &str) -> Option<&'static ThemeEntry> {
    THEMES.iter().find(|entry| entry.id == id)
}

/// 按持久化 id 取主题；未知 id 时按 `dark` 回退到对应族默认。
pub fn theme_by_id_or_default(id: &str, dark: bool) -> Theme {
    theme_by_id(id)
        .map(|entry| entry.theme)
        .unwrap_or(if dark { TOKYO_NIGHT } else { CRISP_PAPER })
}

/// 主题模式（设置面板可覆盖）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThemeMode {
    System,
    Light,
    Dark,
}

impl ThemeMode {
    pub const ALL: [ThemeMode; 3] = [ThemeMode::System, ThemeMode::Light, ThemeMode::Dark];

    pub fn label(&self) -> &'static str {
        match self {
            ThemeMode::System => "跟随系统",
            ThemeMode::Light => "亮色",
            ThemeMode::Dark => "暗色",
        }
    }

    /// 从设置存储的字符串解析（system/light/dark）。
    pub fn from_name(name: &str) -> ThemeMode {
        match name {
            "light" => ThemeMode::Light,
            "dark" => ThemeMode::Dark,
            _ => ThemeMode::System,
        }
    }

    pub fn next(self) -> ThemeMode {
        match self {
            ThemeMode::System => ThemeMode::Light,
            ThemeMode::Light => ThemeMode::Dark,
            ThemeMode::Dark => ThemeMode::System,
        }
    }

    /// 解析当前模式与窗口系统外观组合后的实际暗色标志。
    pub fn is_dark(self, appearance: WindowAppearance) -> bool {
        match self {
            ThemeMode::System => {
                matches!(
                    appearance,
                    WindowAppearance::Dark | WindowAppearance::VibrantDark
                )
            }
            ThemeMode::Light => false,
            ThemeMode::Dark => true,
        }
    }
}

/// UI 侧偏好快照（app 层注入/持久化）。仅承载排版相关字段；
/// 主题族 id 与模式等由 app 层设置直接传给 `theme_for_settings` /
/// `theme_for_mode`。AI、自动保存等业务字段一律不进本结构。
#[derive(Debug, Clone, PartialEq)]
pub struct UiPrefs {
    /// 正文字体族（候选见 `BODY_FONT_CANDIDATES`）。
    pub body_font: String,
    /// 等宽字体族（候选见 `MONO_FONT_CANDIDATES`）。
    pub mono_font: String,
    /// 正文字号（px，范围见 `FONT_SIZE_MIN_UI` / `FONT_SIZE_MAX_UI`）。
    pub base_font_size: f32,
    /// 正文行高倍率（如 1.35 / 1.45 / 1.65 / 1.85）。
    pub line_height: f32,
}

impl Default for UiPrefs {
    fn default() -> Self {
        Self {
            body_font: "Noto Sans CJK SC".into(),
            mono_font: "Maple Mono NF CN".into(),
            base_font_size: 18.0,
            line_height: 1.45,
        }
    }
}

/// 按偏好快照 + 模式 + 窗口外观解析实际主题。
///
/// nextnote 的偏好目前仅承载排版字段，主题选择只取决于模式与系统外观；
/// 保留 `prefs` 参数以对齐 app 层调用形态，未来可承载高对比度等主题相关偏好。
pub fn theme_for_settings(prefs: &UiPrefs, mode: ThemeMode, appearance: WindowAppearance) -> Theme {
    let _ = prefs;
    theme_for_mode(mode, appearance)
}

/// 按设置里的亮/暗主题 id + 模式解析主题（app 层启动与切换时调用）。
pub fn theme_for_ids(
    dark_id: &str,
    light_id: &str,
    mode: ThemeMode,
    appearance: WindowAppearance,
) -> Theme {
    let dark = match mode {
        ThemeMode::System => {
            appearance == WindowAppearance::Dark || appearance == WindowAppearance::VibrantDark
        }
        ThemeMode::Light => false,
        ThemeMode::Dark => true,
    };
    theme_by_id_or_default(if dark { dark_id } else { light_id }, dark)
}

/// 旧接口（默认主题）：按窗口外观选择各族默认——`TextInput` 等仅持有
/// 模式信息的轻量组件，以及未知设置回退时使用。
pub fn theme_for(appearance: WindowAppearance) -> Theme {
    match appearance {
        WindowAppearance::Dark | WindowAppearance::VibrantDark => TOKYO_NIGHT,
        _ => CRISP_PAPER,
    }
}

/// 兼容入口：仅以模式 + 外观选择默认主题（不感知自定义主题 id）。
pub fn theme_for_mode(mode: ThemeMode, appearance: WindowAppearance) -> Theme {
    match mode {
        ThemeMode::System => theme_for(appearance),
        ThemeMode::Light => CRISP_PAPER,
        ThemeMode::Dark => TOKYO_NIGHT,
    }
}

/// 正文字体候选（与 app 层 settings 候选一致；设置窗口字体下拉内置置顶项）。
pub const BODY_FONT_CANDIDATES: [&str; 4] = [
    "Noto Sans CJK SC",
    "LXGW WenKai Screen",
    "WenQuanYi Zen Hei",
    "Maple Mono NF CN",
];

/// 等宽字体候选。
pub const MONO_FONT_CANDIDATES: [&str; 3] = [
    "Maple Mono NF CN",
    "Noto Sans Mono CJK SC",
    "DejaVu Sans Mono",
];

/// 设置面板的字号范围（与 app 层 settings 一致）。
pub const FONT_SIZE_MIN_UI: f32 = 12.0;
pub const FONT_SIZE_MAX_UI: f32 = 28.0;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dark_and_light_are_distinct() {
        assert_eq!(theme_for(WindowAppearance::Dark).bg, TOKYO_NIGHT.bg);
        assert_eq!(theme_for(WindowAppearance::Light).bg, CRISP_PAPER.bg);
        assert_ne!(TOKYO_NIGHT.bg, CRISP_PAPER.bg);
        assert_ne!(TOKYO_NIGHT.fg, CRISP_PAPER.fg);
    }

    /// 回归：`跟随系统` 必须按窗口外观解析到对应亮/暗族主题；显式亮/暗
    /// 模式不随外观变化。app 层的窗口外观监听依赖这个语义。
    #[test]
    fn system_mode_follows_appearance_explicit_ignores_it() {
        let sys_dark = theme_for_ids(
            "tokyo-night",
            "crisp-paper",
            ThemeMode::System,
            WindowAppearance::Dark,
        );
        let sys_light = theme_for_ids(
            "tokyo-night",
            "crisp-paper",
            ThemeMode::System,
            WindowAppearance::Light,
        );
        assert_eq!(sys_dark.bg, TOKYO_NIGHT.bg);
        assert_eq!(sys_light.bg, CRISP_PAPER.bg);
        assert_ne!(sys_dark.bg, sys_light.bg);

        // 显式暗色：即便外观是亮色也用暗色主题。
        assert_eq!(
            theme_for_ids(
                "tokyo-night",
                "crisp-paper",
                ThemeMode::Dark,
                WindowAppearance::Light
            )
            .bg,
            TOKYO_NIGHT.bg
        );
        // 显式亮色：即便外观是暗色也用亮色主题。
        assert_eq!(
            theme_for_ids(
                "tokyo-night",
                "crisp-paper",
                ThemeMode::Light,
                WindowAppearance::Dark
            )
            .bg,
            CRISP_PAPER.bg
        );
    }

    #[test]
    fn alpha_tokens_keep_translucent_rgba_channels() {
        for entry in THEMES {
            let theme = entry.theme;
            let sel = gpui::rgba(theme.selection);
            assert!(
                sel.a > 0.1 && sel.a < 0.45,
                "{} selection 应为温和半透明：a={}",
                entry.name,
                sel.a
            );

            let bar = gpui::rgba(theme.muted_bar);
            assert!(bar.a > 0.3 && bar.a < 0.8, "{}", entry.name);

            let mark = gpui::rgba(theme.mark_bg);
            assert!(mark.a > 0.15 && mark.a < 0.75, "{}", entry.name);

            let accent = gpui::rgba(theme.accent_bar);
            assert!(accent.a > 0.4 && accent.a < 0.9, "{}", entry.name);
        }
    }

    #[test]
    fn theme_is_dark_matches_registry_entry_and_heuristic_fallback() {
        // 内置主题：与注册表 dark 标记逐一吻合
        for entry in THEMES {
            assert_eq!(entry.theme.is_dark(), entry.dark, "{}", entry.name);
        }
        // 注册表之外的自定义主题：按 bg 相对亮度回退判断
        let custom_dark = Theme {
            bg: 0x101010,
            ..TOKYO_NIGHT
        };
        assert!(custom_dark.is_dark());
        let custom_light = Theme {
            bg: 0xf0f0f0,
            ..TOKYO_NIGHT
        };
        assert!(!custom_light.is_dark());
    }

    #[test]
    fn registry_ids_unique_and_families_complete() {
        let mut ids: Vec<_> = THEMES.iter().map(|e| e.id).collect();
        ids.sort_unstable();
        let len = ids.len();
        ids.dedup();
        assert_eq!(ids.len(), len, "主题 id 不得重复");
        assert!(THEMES.iter().any(|e| e.dark), "缺暗色主题");
        assert!(THEMES.iter().any(|e| !e.dark), "缺亮色主题");
        // 默认 id 必须能命中
        assert_eq!(
            theme_by_id(DEFAULT_DARK_THEME_ID).unwrap().id,
            DEFAULT_DARK_THEME_ID
        );
        assert_eq!(
            theme_by_id(DEFAULT_LIGHT_THEME_ID).unwrap().id,
            DEFAULT_LIGHT_THEME_ID
        );
    }

    #[test]
    fn theme_for_settings_respects_mode_and_appearance() {
        let prefs = UiPrefs::default();

        // 强制模式直接取对应族默认主题（与外观无关）
        assert_eq!(
            theme_for_settings(&prefs, ThemeMode::Dark, WindowAppearance::Light).bg,
            TOKYO_NIGHT.bg
        );
        assert_eq!(
            theme_for_settings(&prefs, ThemeMode::Light, WindowAppearance::Dark).bg,
            CRISP_PAPER.bg
        );
        // 跟随系统：按外观取对应族
        assert_eq!(
            theme_for_settings(&prefs, ThemeMode::System, WindowAppearance::Dark).bg,
            TOKYO_NIGHT.bg
        );
        assert_eq!(
            theme_for_settings(&prefs, ThemeMode::System, WindowAppearance::Light).bg,
            CRISP_PAPER.bg
        );
    }

    #[test]
    fn ui_prefs_defaults_align_with_font_candidates() {
        let prefs = UiPrefs::default();
        assert!(BODY_FONT_CANDIDATES.contains(&prefs.body_font.as_str()));
        assert!(MONO_FONT_CANDIDATES.contains(&prefs.mono_font.as_str()));
        assert!((FONT_SIZE_MIN_UI..=FONT_SIZE_MAX_UI).contains(&prefs.base_font_size));
        assert!(prefs.line_height > 1.0);
    }

    #[test]
    fn surface_hierarchy_is_well_ordered() {
        // 亮色：纸张纯白 bg > 边栏 surface > 代码卡 code_bg > 控件 body_bg
        const {
            assert!(
                CRISP_PAPER.bg > CRISP_PAPER.surface
                    && CRISP_PAPER.surface > CRISP_PAPER.code_bg
                    && CRISP_PAPER.code_bg > CRISP_PAPER.body_bg
            )
        };
        // 暗色：控件 body_bg > 纸张 bg > 凹陷边栏 surface > 代码卡 code_bg
        const {
            assert!(
                TOKYO_NIGHT.body_bg > TOKYO_NIGHT.bg
                    && TOKYO_NIGHT.bg > TOKYO_NIGHT.surface
                    && TOKYO_NIGHT.surface > TOKYO_NIGHT.code_bg
            )
        };
        assert!(!ThemeMode::Light.is_dark(WindowAppearance::Dark));
        assert!(ThemeMode::Dark.is_dark(WindowAppearance::Light));
        // 其余主题的层次合理性（运行时校验：暗色 body>bg>surface，亮色 bg>surface）
        for entry in THEMES {
            let t = entry.theme;
            if entry.dark {
                assert!(
                    t.body_bg > t.bg && t.bg > t.surface,
                    "{} 层次失序",
                    entry.name
                );
            } else {
                assert!(t.bg > t.surface, "{} 层次失序", entry.name);
            }
        }
    }
}

#[cfg(test)]
mod token_tests {
    use super::*;

    #[test]
    fn on_accent_prefers_readable_contrast() {
        assert_eq!(on_accent(0x1e66f5), 0xffffff, "深蓝底用白字");
        assert_eq!(on_accent(0xebcb8b), 0x111111, "浅黄底用深字");
        assert_eq!(on_accent(0x8fa1b3), 0x111111, "浅蓝底用深字");
    }

    /// 亮色主题的弱化文字在 bg / surface / body_bg 上都应达到 WCAG AA。
    #[test]
    fn light_themes_muted_meets_wcag_aa() {
        for entry in THEMES {
            if entry.dark {
                continue;
            }
            let theme = entry.theme;
            for background in [theme.bg, theme.surface, theme.body_bg] {
                let ratio = contrast_ratio(theme.muted, background);
                assert!(ratio >= 4.5, "{} muted 对比度 {ratio:.2} < 4.5", entry.id);
            }
        }
    }

    /// 亮色主题的代码块底色必须与面板底色拉开层次（任一通道 ≥ 12/255）。
    #[test]
    fn light_code_bg_is_layered_from_surface() {
        for entry in THEMES {
            if entry.dark {
                continue;
            }
            let surface = entry.theme.surface;
            let code = entry.theme.code_bg;
            let diff = [16, 8, 0]
                .iter()
                .map(|shift| {
                    (((surface >> shift) & 0xff) as i32 - ((code >> shift) & 0xff) as i32).abs()
                })
                .max()
                .unwrap();
            assert!(
                diff >= 12,
                "{} code_bg 与 surface 层次不足：{diff}",
                entry.id
            );
        }
    }
}
