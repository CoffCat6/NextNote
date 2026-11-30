#!/usr/bin/env python3
"""生成 NextNote 应用图标 SVG——全部文字为手绘矢量路径，
不依赖系统字体（三平台渲染一致）。

产物写入 assets/nextnote.svg（.desktop / AppImage / macOS bundle 共用）。
预览：cargo run --example ... 或 magick assets/nextnote.svg assets/nextnote.png
字形库：单位网格 stroke 字形（cap 高 100），新增字符在 GLYPHS 表添加。

TODO(M3)：assets 目录尚未建立，本脚本输出前需先 mkdir assets；
TODO(M3)：图标内容（M↓ 面板与"MARKDOWN EDIT"小字）沿用源仓库旧设计，
需按 NextNote 品牌重绘（如"NEXT NOTE"字样 + 文档/笔形元素）。
"""

# 字形库：单位网格，cap 高 = 100，y 向下，0 为 cap 顶线，100 为基线。
# 每个字形 = (宽度, [笔画...])，笔画为折线点列或 ("arc", ...) 路径段。
GLYPHS = {
    "M": (100, [[(0, 100), (0, 0), (50, 55), (100, 0), (100, 100)]]),
    "A": (96, [[(0, 100), (48, 0), (96, 100)], [(20, 64), (76, 64)]]),
    "R": (86, [[(0, 100), (0, 0), (55, 0), ("arc", 55, 0, 55, 58, 29), (0, 58)], [(32, 58), (86, 100)]]),
    "K": (84, [[(0, 100), (0, 0)], [(0, 58), (74, 0)], [(26, 48), (84, 100)]]),
    "D": (92, [[(0, 100), (0, 0), (40, 0), ("arc", 40, 0, 40, 100, 52), (0, 100)]]),
    "O": (100, [[("arc", 50, 0, 50, 100, 50), ("arc", 50, 100, 50, 0, 50)]]),
    "W": (116, [[(0, 0), (29, 100), (58, 34), (87, 100), (116, 0)]]),
    "N": (90, [[(0, 100), (0, 0), (90, 100), (90, 0)]]),
    "E": (76, [[(0, 100), (0, 0), (86, 0)], [(0, 52), (63, 52)], [(0, 100), (86, 100)]]),
    "I": (28, [[(14, 0), (14, 100)]]),
    "T": (92, [[(0, 0), (92, 0)], [(46, 0), (46, 100)]]),
    "X": (88, [[(0, 0), (88, 100)], [(88, 0), (0, 100)]]),
    " ": (56, []),
}


def stroke_path(strokes, ox, oy, sx, sy):
    """把单位字形笔画转为绝对坐标 path 字符串。"""
    parts = []
    for stroke in strokes:
        d = []
        first = True
        for pt in stroke:
            if isinstance(pt, tuple) and len(pt) == 2:
                x, y = ox + pt[0] * sx, oy + pt[1] * sy
                d.append(f"M{x:.1f} {y:.1f}" if first else f"L{x:.1f} {y:.1f}")
                first = False
            else:
                kind, x1, y1, x2, y2, r = pt
                ax, ay = ox + x1 * sx, oy + y1 * sy
                bx, by = ox + x2 * sx, oy + y2 * sy
                rr = r * sx
                if first:
                    d.append(f"M{ax:.1f} {ay:.1f}")
                else:
                    d.append(f"L{ax:.1f} {ay:.1f}")
                d.append(f"A{rr:.1f} {rr * sy / sx:.1f} 0 0 1 {bx:.1f} {by:.1f}")
                first = False
        parts.append(" ".join(d))
    return "".join(f'<path d="{d}"/>' for d in parts)


def text_width(text, sx):
    return sum(GLYPHS[c][0] for c in text) * sx + (len(text) - 1) * 0  # 字距由调用处算


def render_text(text, ox, oy, sx, sy, tracking, color, stroke_w, opacity=1.0):
    """渲染一行大写文字为 SVG path 组；sx/sy 为单位缩放，tracking 为字间额外像素。"""
    cursor = ox
    paths = []
    for ch in text:
        w, strokes = GLYPHS[ch]
        if strokes:
            paths.append(stroke_path(strokes, cursor, oy, sx, sy))
        cursor += w * sx + tracking
    body = "".join(paths)
    op = f' fill-opacity="{opacity}"' if opacity < 1.0 else ""
    return f'<g stroke="{color}" stroke-width="{stroke_w}" stroke-linecap="round" stroke-linejoin="round" fill="none"{op}>{body}</g>'


def text_track_width(text, sx, tracking):
    return sum(GLYPHS[c][0] * sx for c in text) + tracking * (len(text) - 1)


def main():
    W = H = 512
    white = "#ffffff"
    parts = []
    parts.append(
        '<svg width="512" height="512" viewBox="0 0 512 512" xmlns="http://www.w3.org/2000/svg">'
    )
    parts.append(
        '<defs><linearGradient id="bg" x1="0" y1="0" x2="0" y2="1">'
        '<stop offset="0" stop-color="#4f6ef7"/><stop offset="1" stop-color="#7c5cf0"/>'
        "</linearGradient></defs>"
    )
    # 底板：圆角方 + 顶部微高光
    parts.append(f'<rect width="{W}" height="{H}" rx="116" fill="url(#bg)"/>')
    parts.append(f'<rect width="{W}" height="260" rx="116" fill="{white}" fill-opacity="0.05"/>')

    # Markdown 面板（M↓ 的经典容器）
    px_, py_, pw, ph = 106, 76, 300, 168
    parts.append(
        f'<rect x="{px_}" y="{py_}" width="{pw}" height="{ph}" rx="26" fill="none" stroke="{white}" stroke-width="16"/>'
    )
    # 面板内 M（缩放自字形库）：cap 高 92，起点面板内左上
    m_sx, m_sy = 0.86, 0.92
    m_w = GLYPHS["M"][0] * m_sx
    m_x = px_ + 28
    m_y = py_ + 38
    parts.append(render_text("M", m_x, m_y, m_sx, m_sy, 0, white, 17))
    # 下箭头
    ax = px_ + pw - 76
    top, bot = m_y, m_y + 92
    parts.append(
        f'<g stroke="{white}" stroke-width="17" stroke-linecap="round" stroke-linejoin="round" fill="none">'
        f'<path d="M{ax} {top} L{ax} {bot}"/>'
        f'<path d="M{ax - 26} {bot - 27} L{ax} {bot} L{ax + 26} {bot - 27}"/>'
        "</g>"
    )

    # NEXT 字标（大）：cap 高 64
    s1 = 0.64
    tr1 = 14
    w1 = text_track_width("NEXT", s1, tr1)
    parts.append(render_text("NEXT", (W - w1) / 2, 300, s1, s1, tr1, white, 9.5))

    # MARKDOWN EDIT 小标：cap 高 30，宽字距
    s2 = 0.24
    tr2 = 10
    w2 = text_track_width("MARKDOWN EDIT", s2, tr2)
    parts.append(render_text("MARKDOWN EDIT", (W - w2) / 2, 398, s2, s2, tr2, white, 4.4, 0.94))

    parts.append("</svg>")
    svg = "\n".join(parts)
    out = "assets/nextnote.svg"
    with open(out, "w") as f:
        f.write(svg)
    print(f"written {out}")


if __name__ == "__main__":
    main()
