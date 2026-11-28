//! Color palettes. Every color the editor draws comes from the active
//! `Palette`; views call `theme::p()` while rendering.

use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThemeKind {
    Dark,
    Light,
}

/// Colors are 0xRRGGBB, except the `*_a` fields which are 0xRRGGBBAA.
#[derive(Debug, Clone, Copy)]
pub struct Palette {
    pub bg: u32,
    pub panel: u32,
    pub hover: u32,
    pub line: u32,
    pub border: u32,
    pub fg: u32,
    pub dim: u32,
    pub accent: u32,
    pub red: u32,
    pub yellow: u32,
    pub gutter_text: u32,
    pub added: u32,
    pub modified: u32,
    pub deleted: u32,
    pub cursor: u32,
    pub cursor_other_a: u32,
    pub selection_a: u32,
    pub find_selection_a: u32,
    pub find_match_a: u32,
    pub find_current_a: u32,
    pub banner_bg: u32,
    pub banner_border: u32,
    pub syn_keyword: u32,
    pub syn_string: u32,
    pub syn_number: u32,
    pub syn_comment: u32,
    pub syn_function: u32,
    pub syn_type: u32,
    pub syn_property: u32,
    pub syn_constant: u32,
    pub syn_operator: u32,
    pub syn_punctuation: u32,
    pub syn_variable: u32,
}

pub const DARK: Palette = Palette {
    bg: 0x1e2227,
    panel: 0x21252b,
    hover: 0x2c313a,
    line: 0x2c313a,
    border: 0x3e4451,
    fg: 0xdcdfe4,
    dim: 0x7f848e,
    accent: 0x61afef,
    red: 0xe06c75,
    yellow: 0xe5c07b,
    gutter_text: 0x636d83,
    added: 0x3fb950,
    modified: 0xd29922,
    deleted: 0xf85149,
    cursor: 0x528bff,
    cursor_other_a: 0x528bffaa,
    selection_a: 0x3e86ff55,
    find_selection_a: 0x3e86ff66,
    find_match_a: 0xe5c07b55,
    find_current_a: 0xe5c07bcc,
    banner_bg: 0x3a3320,
    banner_border: 0x5c4a1e,
    syn_keyword: 0xc678dd,
    syn_string: 0x98c379,
    syn_number: 0xd19a66,
    syn_comment: 0x7f848e,
    syn_function: 0x61afef,
    syn_type: 0xe5c07b,
    syn_property: 0xe06c75,
    syn_constant: 0xd19a66,
    syn_operator: 0x56b6c2,
    syn_punctuation: 0xabb2bf,
    syn_variable: 0xdcdfe4,
};

pub const LIGHT: Palette = Palette {
    bg: 0xfafafa,
    panel: 0xeceef1,
    hover: 0xdfe2e8,
    line: 0xd8dce3,
    border: 0xc3c8d2,
    fg: 0x383a42,
    dim: 0x6b7080,
    accent: 0x1f6fc4,
    red: 0xc4372f,
    yellow: 0x8a6100,
    gutter_text: 0x80869a,
    added: 0x1a7f37,
    modified: 0x9a6700,
    deleted: 0xcf222e,
    cursor: 0x2457d6,
    cursor_other_a: 0x2457d6aa,
    selection_a: 0x4a86e855,
    find_selection_a: 0x4a86e866,
    find_match_a: 0xe0a80066,
    find_current_a: 0xf0a800aa,
    banner_bg: 0xfff3cd,
    banner_border: 0xe3c76a,
    syn_keyword: 0xa626a4,
    syn_string: 0x2e7d32,
    syn_number: 0x986801,
    syn_comment: 0x7a7f8c,
    syn_function: 0x1f5fbf,
    syn_type: 0x8a5a00,
    syn_property: 0xc2363f,
    syn_constant: 0x986801,
    syn_operator: 0x0b7285,
    syn_punctuation: 0x52565f,
    syn_variable: 0x383a42,
};

impl Palette {
    pub const fn of(kind: ThemeKind) -> &'static Palette {
        match kind {
            ThemeKind::Dark => &DARK,
            ThemeKind::Light => &LIGHT,
        }
    }

    /// (name, value) for every key, in declaration order.
    pub fn entries(&self) -> Vec<(&'static str, u32)> {
        vec![
            ("bg", self.bg),
            ("panel", self.panel),
            ("hover", self.hover),
            ("line", self.line),
            ("border", self.border),
            ("fg", self.fg),
            ("dim", self.dim),
            ("accent", self.accent),
            ("red", self.red),
            ("yellow", self.yellow),
            ("gutter_text", self.gutter_text),
            ("added", self.added),
            ("modified", self.modified),
            ("deleted", self.deleted),
            ("cursor", self.cursor),
            ("cursor_other_a", self.cursor_other_a),
            ("selection_a", self.selection_a),
            ("find_selection_a", self.find_selection_a),
            ("find_match_a", self.find_match_a),
            ("find_current_a", self.find_current_a),
            ("banner_bg", self.banner_bg),
            ("banner_border", self.banner_border),
            ("syn_keyword", self.syn_keyword),
            ("syn_string", self.syn_string),
            ("syn_number", self.syn_number),
            ("syn_comment", self.syn_comment),
            ("syn_function", self.syn_function),
            ("syn_type", self.syn_type),
            ("syn_property", self.syn_property),
            ("syn_constant", self.syn_constant),
            ("syn_operator", self.syn_operator),
            ("syn_punctuation", self.syn_punctuation),
            ("syn_variable", self.syn_variable),
        ]
    }
}

static LIGHT_ON: AtomicBool = AtomicBool::new(false);

pub fn set(kind: ThemeKind) {
    LIGHT_ON.store(kind == ThemeKind::Light, Ordering::Relaxed);
}

pub fn kind() -> ThemeKind {
    if LIGHT_ON.load(Ordering::Relaxed) {
        ThemeKind::Light
    } else {
        ThemeKind::Dark
    }
}

/// The active palette.
pub fn p() -> &'static Palette {
    Palette::of(kind())
}

/// WCAG relative luminance contrast ratio of two 0xRRGGBB colors.
pub fn contrast(a: u32, b: u32) -> f64 {
    fn lum(c: u32) -> f64 {
        let ch = |s: u32| {
            let v = ((c >> s) & 0xff) as f64 / 255.0;
            if v <= 0.03928 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
        };
        0.2126 * ch(16) + 0.7152 * ch(8) + 0.0722 * ch(0)
    }
    let (x, y) = (lum(a), lum(b));
    (x.max(y) + 0.05) / (x.min(y) + 0.05)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_key_defined_in_both_palettes() {
        let d = DARK.entries();
        let l = LIGHT.entries();
        assert_eq!(d.len(), l.len());
        for ((dn, dv), (ln, lv)) in d.iter().zip(l.iter()) {
            assert_eq!(dn, ln);
            if dn.ends_with("_a") {
                assert!(*dv > 0xffffff && *lv > 0xffffff, "{dn} needs alpha");
            } else {
                assert!(*dv <= 0xffffff && *lv <= 0xffffff, "{dn} out of range");
            }
        }
        assert_ne!(DARK.bg, LIGHT.bg);
    }

    #[test]
    fn light_text_has_contrast() {
        for pal in [&DARK, &LIGHT] {
            assert!(contrast(pal.fg, pal.bg) >= 7.0);
            for c in [pal.syn_keyword, pal.syn_string, pal.syn_number, pal.syn_function, pal.syn_type, pal.syn_property, pal.syn_operator, pal.syn_punctuation, pal.accent, pal.red] {
                assert!(contrast(c, pal.bg) >= 3.5, "{c:06x} on {:06x}", pal.bg);
            }
            assert!(contrast(pal.dim, pal.bg) >= 3.5);
            assert!(contrast(pal.fg, pal.panel) >= 6.0);
        }
    }
}
