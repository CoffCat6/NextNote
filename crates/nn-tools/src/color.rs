//! 颜色格式互转：HEX / RGB / HSL。
//!
//! 支持输入 `#rgb`、`#rgba`、`#rrggbb`、`#rrggbbaa`、`rgb(r,g,b)`、
//! `rgba(r,g,b,a)`（a 支持 0–1 浮点或 0–255 整数）、`hsl(h,s%,l%)`。
//! 输出同时给出 HEX / RGB / HSL 三种写法。

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rgba {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    /// 0–1。
    pub a: f32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ColorReport {
    pub rgba: Rgba,
    pub hex: String,
    pub rgb: String,
    pub hsl: String,
}

/// 解析颜色字符串。
pub fn parse(input: &str) -> Result<Rgba, String> {
    let text = input.trim();
    if text.is_empty() {
        return Err("颜色不能为空".to_string());
    }
    let lower = text.to_ascii_lowercase();
    if lower.starts_with("rgb") {
        return parse_rgb(text);
    }
    if lower.starts_with("hsl") {
        return parse_hsl(text);
    }
    parse_hex(text)
}

fn parse_hex(text: &str) -> Result<Rgba, String> {
    let hex = text.trim_start_matches('#');
    if !hex.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(format!("HEX 含非法字符：{text}"));
    }
    let expand = |c: char| -> u8 {
        let v = c.to_digit(16).unwrap_or(0) as u8;
        v * 16 + v
    };
    match hex.len() {
        3 => Ok(Rgba {
            r: expand(hex.as_bytes()[0] as char),
            g: expand(hex.as_bytes()[1] as char),
            b: expand(hex.as_bytes()[2] as char),
            a: 1.0,
        }),
        4 => Ok(Rgba {
            r: expand(hex.as_bytes()[0] as char),
            g: expand(hex.as_bytes()[1] as char),
            b: expand(hex.as_bytes()[2] as char),
            a: expand(hex.as_bytes()[3] as char) as f32 / 255.0,
        }),
        6 => Ok(Rgba {
            r: u8::from_str_radix(&hex[0..2], 16).unwrap(),
            g: u8::from_str_radix(&hex[2..4], 16).unwrap(),
            b: u8::from_str_radix(&hex[4..6], 16).unwrap(),
            a: 1.0,
        }),
        8 => Ok(Rgba {
            r: u8::from_str_radix(&hex[0..2], 16).unwrap(),
            g: u8::from_str_radix(&hex[2..4], 16).unwrap(),
            b: u8::from_str_radix(&hex[4..6], 16).unwrap(),
            a: u8::from_str_radix(&hex[6..8], 16).unwrap() as f32 / 255.0,
        }),
        _ => Err(format!("HEX 长度应为 3/4/6/8 位：{text}")),
    }
}

fn parse_rgb(text: &str) -> Result<Rgba, String> {
    let inner = text
        .split_once('(')
        .and_then(|(_, rest)| rest.rsplit_once(')'))
        .map(|(inner, _)| inner)
        .ok_or_else(|| "RGB 格式应为 rgb(r, g, b)".to_string())?;
    let parts: Vec<&str> = inner.split(',').collect();
    if parts.len() != 3 && parts.len() != 4 {
        return Err("RGB 需要 3 或 4 个分量".to_string());
    }
    let channel = |part: &str| -> Result<u8, String> {
        part.trim()
            .parse::<u8>()
            .map_err(|_| format!("颜色分量无效：{part}"))
    };
    let r = channel(parts[0])?;
    let g = channel(parts[1])?;
    let b = channel(parts[2])?;
    let a = if parts.len() == 4 {
        parse_alpha(parts[3].trim())?
    } else {
        1.0
    };
    Ok(Rgba { r, g, b, a })
}

fn parse_alpha(text: &str) -> Result<f32, String> {
    let value: f32 = text.parse().map_err(|_| format!("透明度无效：{text}"))?;
    if value > 1.0 {
        // 0–255 的整数写法
        Ok((value.min(255.0)) / 255.0)
    } else {
        Ok(value.clamp(0.0, 1.0))
    }
}

fn parse_hsl(text: &str) -> Result<Rgba, String> {
    let inner = text
        .split_once('(')
        .and_then(|(_, rest)| rest.rsplit_once(')'))
        .map(|(inner, _)| inner)
        .ok_or_else(|| "HSL 格式应为 hsl(h, s%, l%)".to_string())?;
    let parts: Vec<&str> = inner.split(',').collect();
    if parts.len() != 3 {
        return Err("HSL 需要 3 个分量".to_string());
    }
    let h = parts[0]
        .trim()
        .trim_end_matches("deg")
        .parse::<f64>()
        .map_err(|_| format!("色相无效：{}", parts[0]))?;
    let s = percent(parts[1])?;
    let l = percent(parts[2])?;
    let (r, g, b) = hsl_to_rgb(h, s, l);
    Ok(Rgba { r, g, b, a: 1.0 })
}

fn percent(text: &str) -> Result<f64, String> {
    text.trim()
        .trim_end_matches('%')
        .parse::<f64>()
        .map(|value| value / 100.0)
        .map_err(|_| format!("百分比无效：{text}"))
}

/// RGB → HSL（h 0–360，s/l 0–1）。
pub fn rgb_to_hsl(r: u8, g: u8, b: u8) -> (f64, f64, f64) {
    let (r, g, b) = (r as f64 / 255.0, g as f64 / 255.0, b as f64 / 255.0);
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let delta = max - min;
    let l = (max + min) / 2.0;
    if delta <= f64::EPSILON {
        return (0.0, 0.0, l);
    }
    let s = if l < 0.5 {
        delta / (max + min)
    } else {
        delta / (2.0 - max - min)
    };
    let h = if (max - r).abs() < f64::EPSILON {
        ((g - b) / delta).rem_euclid(6.0)
    } else if (max - g).abs() < f64::EPSILON {
        (b - r) / delta + 2.0
    } else {
        (r - g) / delta + 4.0
    };
    (h * 60.0, s, l)
}

/// HSL → RGB（h 0–360，s/l 0–1）。
pub fn hsl_to_rgb(h: f64, s: f64, l: f64) -> (u8, u8, u8) {
    let h = h.rem_euclid(360.0) / 360.0;
    let s = s.clamp(0.0, 1.0);
    let l = l.clamp(0.0, 1.0);
    if s <= f64::EPSILON {
        let v = (l * 255.0).round() as u8;
        return (v, v, v);
    }
    let q = if l < 0.5 {
        l * (1.0 + s)
    } else {
        l + s - l * s
    };
    let p = 2.0 * l - q;
    let hue = |mut t: f64| -> f64 {
        if t < 0.0 {
            t += 1.0;
        }
        if t > 1.0 {
            t -= 1.0;
        }
        if t < 1.0 / 6.0 {
            p + (q - p) * 6.0 * t
        } else if t < 0.5 {
            q
        } else if t < 2.0 / 3.0 {
            p + (q - p) * (2.0 / 3.0 - t) * 6.0
        } else {
            p
        }
    };
    let r = (hue(h + 1.0 / 3.0) * 255.0).round() as u8;
    let g = (hue(h) * 255.0).round() as u8;
    let b = (hue(h - 1.0 / 3.0) * 255.0).round() as u8;
    (r, g, b)
}

/// 解析并生成三种格式的完整报告。
pub fn convert(input: &str) -> Result<ColorReport, String> {
    let rgba = parse(input)?;
    let (h, s, l) = rgb_to_hsl(rgba.r, rgba.g, rgba.b);
    let alpha_hex = (rgba.a * 255.0).round() as u8;
    let hex = if rgba.a >= 0.999 {
        format!("#{:02x}{:02x}{:02x}", rgba.r, rgba.g, rgba.b)
    } else {
        format!(
            "#{:02x}{:02x}{:02x}{:02x}",
            rgba.r, rgba.g, rgba.b, alpha_hex
        )
    };
    let rgb = if rgba.a >= 0.999 {
        format!("rgb({}, {}, {})", rgba.r, rgba.g, rgba.b)
    } else {
        format!(
            "rgba({}, {}, {}, {})",
            rgba.r,
            rgba.g,
            rgba.b,
            format!("{:.2}", rgba.a)
                .trim_end_matches('0')
                .trim_end_matches('.')
        )
    };
    let hsl = format!(
        "hsl({}, {:.0}%, {:.0}%)",
        h.round() as i64,
        s * 100.0,
        l * 100.0
    );
    Ok(ColorReport {
        rgba,
        hex,
        rgb,
        hsl,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_variants_parse() {
        assert_eq!(
            parse("#f00").unwrap(),
            Rgba {
                r: 255,
                g: 0,
                b: 0,
                a: 1.0
            }
        );
        assert_eq!(
            parse("0f0").unwrap(),
            Rgba {
                r: 0,
                g: 255,
                b: 0,
                a: 1.0
            }
        );
        assert_eq!(
            parse("#336699").unwrap(),
            Rgba {
                r: 0x33,
                g: 0x66,
                b: 0x99,
                a: 1.0
            }
        );
        let rgba = parse("#33669980").unwrap();
        assert_eq!(rgba.r, 0x33);
        assert!((rgba.a - 0x80 as f32 / 255.0).abs() < 1e-6);
        assert!(parse("#12").is_err());
        assert!(parse("#gggggg").is_err());
    }

    #[test]
    fn rgb_and_hsl_parse() {
        assert_eq!(
            parse("rgb(51, 102, 153)").unwrap(),
            Rgba {
                r: 51,
                g: 102,
                b: 153,
                a: 1.0
            }
        );
        let alpha = parse("rgba(0, 0, 0, 0.5)").unwrap();
        assert!((alpha.a - 0.5).abs() < 1e-6);
        let alpha255 = parse("rgba(255,255,255,128)").unwrap();
        assert!((alpha255.a - 128.0 / 255.0).abs() < 1e-6);
        assert_eq!(
            parse("hsl(210, 50%, 40%)").unwrap(),
            Rgba {
                r: 51,
                g: 102,
                b: 153,
                a: 1.0
            }
        );
        assert!(parse("rgb(1,2)").is_err());
        assert!(parse("hsl(1,2%)").is_err());
    }

    #[test]
    fn conversions_are_inverse() {
        for (r, g, b) in [
            (255, 0, 0),
            (0, 255, 0),
            (0, 0, 255),
            (51, 102, 153),
            (12, 200, 77),
            (250, 250, 250),
        ] {
            let (h, s, l) = rgb_to_hsl(r, g, b);
            assert_eq!(hsl_to_rgb(h, s, l), (r, g, b), "roundtrip {r},{g},{b}");
        }
    }

    #[test]
    fn report_formats() {
        let report = convert("#336699").unwrap();
        assert_eq!(report.hex, "#336699");
        assert_eq!(report.rgb, "rgb(51, 102, 153)");
        assert_eq!(report.hsl, "hsl(210, 50%, 40%)");

        let translucent = convert("#33669980").unwrap();
        assert_eq!(translucent.hex, "#33669980");
        assert!(translucent.rgb.starts_with("rgba(51, 102, 153,"));
    }
}
