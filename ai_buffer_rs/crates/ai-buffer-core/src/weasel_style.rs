use crate::config::{Rgb, ThemePalette};
use std::collections::HashMap;
use std::fs;
use std::path::Path;

#[derive(Debug, Clone)]
pub struct WeaselStyle {
    pub font_face: String,
    pub font_point: f32,
    pub label_font_face: String,
    pub label_font_point: f32,
    pub comment_font_face: String,
    pub comment_font_point: f32,
    pub label_format: String,
    pub corner_radius: i32,
    pub border_width: i32,
    pub candidate_spacing: i32,
    pub color_scheme: String,
    pub color_scheme_dark: String,
    pub schemes: HashMap<String, HashMap<String, u32>>,
}

impl Default for WeaselStyle {
    fn default() -> Self {
        Self {
            font_face: "Microsoft YaHei UI".to_string(),
            font_point: 12.0,
            label_font_face: "Microsoft YaHei UI".to_string(),
            label_font_point: 10.0,
            comment_font_face: "Microsoft YaHei UI".to_string(),
            comment_font_point: 10.0,
            label_format: "%s.".to_string(),
            corner_radius: 6,
            border_width: 1,
            candidate_spacing: 8,
            color_scheme: String::new(),
            color_scheme_dark: String::new(),
            schemes: HashMap::new(),
        }
    }
}

/// Weasel stores colors as 0xBBGGRR (or 0xAABBGGRR with alpha in top byte).
pub fn weasel_bgr_to_rgb(v: u32) -> Rgb {
    Rgb((v & 0xFF) as u8, ((v >> 8) & 0xFF) as u8, ((v >> 16) & 0xFF) as u8)
}

fn luminance(c: Rgb) -> f32 {
    0.299 * (c.0 as f32) + 0.587 * (c.1 as f32) + 0.114 * (c.2 as f32)
}

fn mix_rgb(a: Rgb, b: Rgb, t: f32) -> Rgb {
    let t = t.clamp(0.0, 1.0);
    let ch = |x: u8, y: u8| -> u8 { ((x as f32) * (1.0 - t) + (y as f32) * t).round() as u8 };
    Rgb(ch(a.0, b.0), ch(a.1, b.1), ch(a.2, b.2))
}

fn strip_quotes(s: &str) -> String {
    let t = s.trim();
    if (t.starts_with('"') && t.ends_with('"') && t.len() >= 2)
        || (t.starts_with('\'') && t.ends_with('\'') && t.len() >= 2)
    {
        t[1..t.len() - 1].trim().to_string()
    } else {
        t.to_string()
    }
}

/// Pick the best GDI-friendly font face from Weasel's comma-separated fallback list.
/// Weasel uses DirectWrite fallback across lists like
/// `"Segoe UI Emoji, Microsoft YaHei, SF Pro, Noto Color Emoji"`.
/// In GDI, picking an emoji-only font first breaks CJK metrics, so skip those.
pub fn pick_primary_font(spec: &str) -> String {
    let cleaned = strip_quotes(spec);
    if cleaned.is_empty() {
        return "Microsoft YaHei UI".to_string();
    }
    let parts: Vec<&str> = cleaned.split(',').map(|p| p.trim()).filter(|p| !p.is_empty()).collect();
    for p in &parts {
        let low = p.to_ascii_lowercase();
        if low.contains("emoji") || low.contains("symbol") {
            continue;
        }
        return (*p).to_string();
    }
    parts
        .first()
        .map(|s| (*s).to_string())
        .unwrap_or_else(|| "Microsoft YaHei UI".to_string())
}

fn parse_color_u32(val: &str) -> Option<u32> {
    let s = strip_quotes(val);
    let s = s.split('#').next().unwrap_or("").trim();
    if let Some(hex) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        u32::from_str_radix(hex.trim(), 16).ok()
    } else {
        None
    }
}

fn parse_f32(val: &str) -> Option<f32> {
    strip_quotes(val).parse::<f32>().ok()
}

fn parse_i32(val: &str) -> Option<i32> {
    strip_quotes(val).parse::<i32>().ok()
}

fn split_kv(trimmed: &str) -> Option<(&str, &str)> {
    let (k, v) = trimmed.split_once(':')?;
    let key = k.trim();
    let key = if (key.starts_with('"') && key.ends_with('"') && key.len() >= 2)
        || (key.starts_with('\'') && key.ends_with('\'') && key.len() >= 2)
    {
        &key[1..key.len() - 1]
    } else {
        key
    };
    Some((key, v.trim()))
}

fn leading_spaces(line: &str) -> usize {
    line.bytes().take_while(|b| *b == b' ').count()
}

pub fn parse_weasel_yaml(text: &str) -> WeaselStyle {
    let mut style = WeaselStyle::default();
    let mut section = "";
    let mut in_layout = false;
    let mut layout_indent = 0usize;
    let mut cur_scheme: Option<String> = None;
    let mut scheme_indent = 0usize;

    for raw_line in text.lines() {
        let line = raw_line.trim_end_matches('\r');
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let indent = leading_spaces(line);
        if indent == 0 {
            in_layout = false;
            cur_scheme = None;
            if let Some((k, v)) = split_kv(trimmed) {
                if v.is_empty() {
                    section = match k {
                        "style" => "style",
                        "preset_color_schemes" => "schemes",
                        "patch" => "patch",
                        _ => "",
                    };
                } else {
                    section = "";
                }
            }
            continue;
        }

        let Some((k, v)) = split_kv(trimmed) else {
            continue;
        };

        match section {
            "style" => {
                if in_layout && indent <= layout_indent {
                    in_layout = false;
                }
                if in_layout {
                    match k {
                        "corner_radius" | "round_corner" => {
                            if let Some(n) = parse_i32(v) {
                                style.corner_radius = n.clamp(0, 16);
                            }
                        }
                        "border_width" | "border" => {
                            if let Some(n) = parse_i32(v) {
                                style.border_width = n.clamp(0, 4);
                            }
                        }
                        "candidate_spacing" => {
                            if let Some(n) = parse_i32(v) {
                                style.candidate_spacing = n.clamp(2, 24);
                            }
                        }
                        _ => {}
                    }
                    continue;
                }
                if k == "layout" && v.is_empty() {
                    in_layout = true;
                    layout_indent = indent;
                    continue;
                }
                apply_style_kv(&mut style, k, v);
            }
            "schemes" => {
                if cur_scheme.is_some() && indent <= scheme_indent {
                    cur_scheme = None;
                }
                if v.is_empty() {
                    cur_scheme = Some(k.to_string());
                    scheme_indent = indent;
                    style.schemes.entry(k.to_string()).or_default();
                } else if let Some(ref sname) = cur_scheme {
                    if let Some(col) = parse_color_u32(v) {
                        if let Some(map) = style.schemes.get_mut(sname) {
                            map.insert(k.to_string(), col);
                        }
                    }
                }
            }
            "patch" => {
                // Fallback support for reading weasel.custom.yaml directly
                if let Some(sk) = k.strip_prefix("style/") {
                    if let Some(lk) = sk.strip_prefix("layout/") {
                        match lk {
                            "corner_radius" | "round_corner" => {
                                if let Some(n) = parse_i32(v) {
                                    style.corner_radius = n.clamp(0, 16);
                                }
                            }
                            "candidate_spacing" => {
                                if let Some(n) = parse_i32(v) {
                                    style.candidate_spacing = n.clamp(2, 24);
                                }
                            }
                            _ => {}
                        }
                    } else {
                        apply_style_kv(&mut style, sk, v);
                    }
                }
            }
            _ => {}
        }
    }

    // Ensure label/comment fonts fall back sensibly if omitted
    if style.label_font_face.is_empty() {
        style.label_font_face = style.font_face.clone();
    }
    if style.comment_font_face.is_empty() {
        style.comment_font_face = style.font_face.clone();
    }
    style
}

fn apply_style_kv(style: &mut WeaselStyle, k: &str, v: &str) {
    match k {
        "color_scheme" => style.color_scheme = strip_quotes(v),
        "color_scheme_dark" => style.color_scheme_dark = strip_quotes(v),
        "font_face" => style.font_face = pick_primary_font(v),
        "font_point" => {
            if let Some(pt) = parse_f32(v) {
                if pt >= 6.0 && pt <= 32.0 {
                    style.font_point = pt;
                }
            }
        }
        "label_font_face" => style.label_font_face = pick_primary_font(v),
        "label_font_point" => {
            if let Some(pt) = parse_f32(v) {
                if pt >= 6.0 && pt <= 32.0 {
                    style.label_font_point = pt;
                }
            }
        }
        "comment_font_face" => style.comment_font_face = pick_primary_font(v),
        "comment_font_point" => {
            if let Some(pt) = parse_f32(v) {
                if pt >= 6.0 && pt <= 32.0 {
                    style.comment_font_point = pt;
                }
            }
        }
        "label_format" => {
            let f = strip_quotes(v);
            if !f.is_empty() {
                style.label_format = f;
            }
        }
        _ => {}
    }
}

pub fn load_weasel_style(rime_dir: &Path) -> Option<WeaselStyle> {
    let build_yaml = rime_dir.join("build").join("weasel.yaml");
    if let Ok(content) = fs::read_to_string(&build_yaml) {
        return Some(parse_weasel_yaml(&content));
    }
    let custom_yaml = rime_dir.join("weasel.custom.yaml");
    if let Ok(content) = fs::read_to_string(&custom_yaml) {
        return Some(parse_weasel_yaml(&content));
    }
    None
}

impl WeaselStyle {
    pub fn format_label(&self, one_based_idx: usize) -> String {
        let num = one_based_idx.to_string();
        if self.label_format.contains("%s") {
            self.label_format.replace("%s", &num)
        } else {
            format!("{num}.")
        }
    }

    pub fn active_scheme_map(&self, prefer_dark: bool) -> Option<(&str, &HashMap<String, u32>)> {
        let first = if prefer_dark && !self.color_scheme_dark.is_empty() {
            self.color_scheme_dark.as_str()
        } else {
            self.color_scheme.as_str()
        };
        if !first.is_empty() {
            if let Some(m) = self.schemes.get(first) {
                return Some((first, m));
            }
        }
        if !self.color_scheme.is_empty() {
            if let Some(m) = self.schemes.get(&self.color_scheme) {
                return Some((self.color_scheme.as_str(), m));
            }
        }
        None
    }

    pub fn to_theme_palette(&self, prefer_dark: bool) -> Option<ThemePalette> {
        let (_name, m) = self.active_scheme_map(prefer_dark)?;
        let get = |k: &str| -> Option<Rgb> { m.get(k).map(|v| weasel_bgr_to_rgb(*v)) };

        let bg = get("back_color")?;
        let is_light = luminance(bg) >= 135.0;
        let text_col = get("text_color").unwrap_or(if is_light {
            Rgb(0x1F, 0x29, 0x37)
        } else {
            Rgb(0xE6, 0xE9, 0xF0)
        });
        let cand_fg = get("candidate_text_color").unwrap_or(text_col);
        let cand_label_fg = get("label_color").unwrap_or_else(|| mix_rgb(cand_fg, bg, 0.42));
        let cand_comment_fg =
            get("comment_text_color").unwrap_or_else(|| mix_rgb(cand_fg, bg, 0.35));
        let cand_bg = get("candidate_back_color").unwrap_or(bg);
        let cand_sel_bg = get("hilited_candidate_back_color").unwrap_or_else(|| {
            if is_light {
                Rgb(0x25, 0x63, 0xEB)
            } else {
                Rgb(0x4F, 0x7E, 0xF7)
            }
        });
        let sel_is_light = luminance(cand_sel_bg) >= 150.0;
        let cand_sel_fg = get("hilited_candidate_text_color").unwrap_or(if sel_is_light {
            Rgb(0x11, 0x18, 0x27)
        } else {
            Rgb(0xFF, 0xFF, 0xFF)
        });
        let cand_sel_label_fg = get("hilited_candidate_label_color")
            .or_else(|| get("hilited_label_color"))
            .unwrap_or_else(|| mix_rgb(cand_sel_fg, cand_sel_bg, 0.22));
        let cand_sel_comment_fg = get("hilited_comment_text_color").unwrap_or(cand_sel_fg);
        let border = get("border_color").unwrap_or_else(|| {
            if is_light {
                mix_rgb(bg, Rgb(0x00, 0x00, 0x00), 0.16)
            } else {
                mix_rgb(bg, Rgb(0xFF, 0xFF, 0xFF), 0.16)
            }
        });

        let card_bg = if is_light {
            mix_rgb(bg, Rgb(0xFF, 0xFF, 0xFF), 0.55)
        } else {
            mix_rgb(bg, Rgb(0xFF, 0xFF, 0xFF), 0.06)
        };
        let btn_bg = if is_light {
            mix_rgb(bg, Rgb(0x00, 0x00, 0x00), 0.08)
        } else {
            mix_rgb(bg, Rgb(0xFF, 0xFF, 0xFF), 0.12)
        };
        let muted = mix_rgb(cand_fg, bg, 0.45);
        let hint = mix_rgb(cand_fg, bg, 0.55);
        let accent = if luminance(cand_sel_bg).abs_diff_f32(luminance(bg)) > 25.0 {
            cand_sel_bg
        } else if is_light {
            Rgb(0x25, 0x63, 0xEB)
        } else {
            Rgb(0x7A, 0xA2, 0xF7)
        };
        let accent_fg = if luminance(accent) >= 150.0 {
            Rgb(0x11, 0x18, 0x27)
        } else {
            Rgb(0xFF, 0xFF, 0xFF)
        };

        Some(ThemePalette {
            key: "weasel",
            label: "跟随小狼毫",
            is_light,
            bg,
            bg_alt: card_bg,
            card_bg,
            input_bg: if is_light {
                Rgb(0xFF, 0xFF, 0xFF)
            } else {
                mix_rgb(bg, Rgb(0xFF, 0xFF, 0xFF), 0.08)
            },
            border,
            border_edit: if is_light {
                Rgb(0x16, 0xA3, 0x4A)
            } else {
                Rgb(0x9E, 0xCE, 0x6A)
            },
            fg: cand_fg,
            fg_strong: if is_light {
                mix_rgb(cand_fg, Rgb(0x00, 0x00, 0x00), 0.15)
            } else {
                Rgb(0xFF, 0xFF, 0xFF)
            },
            muted,
            hint,
            accent,
            accent_fg,
            green: if is_light {
                Rgb(0x16, 0xA3, 0x4A)
            } else {
                Rgb(0x9E, 0xCE, 0x6A)
            },
            green_fg: if is_light {
                Rgb(0xFF, 0xFF, 0xFF)
            } else {
                Rgb(0x11, 0x13, 0x18)
            },
            yellow: if is_light {
                Rgb(0xB4, 0x53, 0x09)
            } else {
                Rgb(0xE0, 0xAF, 0x68)
            },
            red: if is_light {
                Rgb(0xDC, 0x26, 0x26)
            } else {
                Rgb(0xF7, 0x76, 0x8E)
            },
            btn_bg,
            btn_fg: cand_fg,
            arrow_fg: if is_light {
                Rgb(0xEA, 0x58, 0x0C)
            } else {
                Rgb(0xFB, 0xBF, 0x24)
            },
            del_bg_pend: if is_light {
                Rgb(0xFE, 0xE2, 0xE2)
            } else {
                Rgb(0x43, 0x24, 0x2B)
            },
            del_fg_pend: if is_light {
                Rgb(0xB9, 0x1C, 0x1C)
            } else {
                Rgb(0xD6, 0x88, 0x96)
            },
            del_bg_cur: Rgb(0xDC, 0x26, 0x26),
            del_fg_cur: Rgb(0xFF, 0xFF, 0xFF),
            add_fg_pend: if is_light {
                Rgb(0x15, 0x80, 0x3D)
            } else {
                Rgb(0x74, 0xA8, 0x63)
            },
            add_bg_cur: if is_light {
                Rgb(0x16, 0xA3, 0x4A)
            } else {
                Rgb(0x22, 0xC5, 0x5E)
            },
            add_fg_cur: if is_light {
                Rgb(0xFF, 0xFF, 0xFF)
            } else {
                Rgb(0x09, 0x1A, 0x0F)
            },
            accepted_fg: if is_light {
                Rgb(0x15, 0x80, 0x3D)
            } else {
                Rgb(0x9E, 0xCE, 0x6A)
            },
            cand_bg,
            cand_fg,
            cand_label_fg,
            cand_comment_fg,
            cand_sel_bg,
            cand_sel_fg,
            cand_sel_label_fg,
            cand_sel_comment_fg,
        })
    }
}

trait AbsDiffF32 {
    fn abs_diff_f32(self, other: f32) -> f32;
}

impl AbsDiffF32 for f32 {
    fn abs_diff_f32(self, other: f32) -> f32 {
        (self - other).abs()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_jianchun() {
        let sample = r#"
preset_color_schemes:
  jianchun:
    back_color: 0xf2f2f2
    border_color: 0xCE7539
    candidate_text_color: 0x000000
    comment_text_color: 0x000000
    hilited_candidate_back_color: 0xCE7539
    hilited_candidate_text_color: 0xffffff
    hilited_comment_text_color: 0xffffff
    hilited_label_color: 0xdedede
    label_color: 0x91897e
    text_color: 0x3c647e
style:
  color_scheme: jianchun
  color_scheme_dark: win11_dark
  comment_font_face: "Microsoft YaHei"
  comment_font_point: 11
  font_face: "Segoe UI Emoji, Microsoft YaHei, SF Pro, Noto Color Emoji"
  font_point: 12
  label_font_face: "Microsoft YaHei"
  label_font_point: 11
  label_format: "%s."
  layout:
    candidate_spacing: 15
    corner_radius: 8
"#;
        let st = parse_weasel_yaml(sample);
        assert_eq!(st.font_face, "Microsoft YaHei");
        assert_eq!(st.font_point, 12.0);
        assert_eq!(st.label_font_point, 11.0);
        assert_eq!(st.comment_font_point, 11.0);
        assert_eq!(st.corner_radius, 8);
        assert_eq!(st.format_label(1), "1.");
        let p = st.to_theme_palette(false).unwrap();
        assert!(p.is_light);
        assert_eq!((p.cand_sel_bg.0, p.cand_sel_bg.1, p.cand_sel_bg.2), (0x39, 0x75, 0xCE));
        assert_eq!((p.bg.0, p.bg.1, p.bg.2), (0xF2, 0xF2, 0xF2));
    }
}
