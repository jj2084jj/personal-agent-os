//! Semantic `DesignTokens` mapped 1:1 from root `DESIGN.md` (`Coinbase-design-analysis`, `POL-UI-01`).
//!
//! Presentation components reference only semantic token slots (`surface_*`, `text_*`,
//! `accent_*`, `status_*`, `border_*`, `RADIUS_*`). Domain logic and `AppFacade` stay
//! completely free of color codes and pixel constants.
//!
//! Coinbase design invariants enforced here and in `crates/ui`:
//! - Primary CTAs use `accent_primary` (`0x0052ff`) + `RADIUS_PILL` (`100.0`).
//! - Semantic status colors (`status_ok`, `status_warn`, `status_danger`) are strictly for
//!   text, indicator dots, and subtle borders — never filled button backgrounds.
//! - Pairing QR codes always render on static white (`0xffffff`) with dark ink (`0x0a0b0d`).

use gpui::{Hsla, WindowAppearance, rgb};
use pao_client::facade::AppearanceMode;

/// `{rounded.pill}`: 100px — all CTA buttons, chips, search pills, and badges.
pub const RADIUS_PILL: f32 = 100.0;
/// `{rounded.xl}`: 24px — feature cards and elevated sheets.
pub const RADIUS_CARD_XL: f32 = 24.0;
/// `{rounded.lg}`: 16px — mid-size cards and inline panels.
pub const RADIUS_CARD_LG: f32 = 16.0;
/// `{rounded.md}`: 12px — text inputs and compact code containers.
pub const RADIUS_INPUT_MD: f32 = 12.0;

/// Static high-contrast QR surface (`#ffffff`) preserved across Light and Dark modes (ADR-023).
pub const QR_SURFACE_LIGHT_HEX: u32 = 0xffffff;
/// Static high-contrast QR module ink (`#0a0b0d`) preserved across Light and Dark modes (ADR-023).
pub const QR_MODULE_DARK_HEX: u32 = 0x0a0b0d;
/// Static subtle QR border (`#dee1e6`) preserved across Light and Dark modes (ADR-023).
pub const QR_BORDER_LIGHT_HEX: u32 = 0xdee1e6;
/// Minimum interactive touch target height on compact/mobile viewports (`DESIGN.md` 44px CTA height).
pub const TOUCH_TARGET_MIN_COMPACT: f32 = 44.0;

/// Exact 24-bit RGB hex values mapped 1:1 from root `DESIGN.md` (`Coinbase-design-analysis`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DesignTokenHex {
    pub surface_canvas: u32,
    pub surface_panel: u32,
    pub surface_elevated: u32,
    pub surface_strong: u32,
    pub surface_user_bubble: u32,
    pub surface_code: u32,
    pub surface_sensitive: u32,
    pub text_primary: u32,
    pub text_secondary: u32,
    pub text_muted: u32,
    pub text_disabled: u32,
    pub text_inverse: u32,
    /// WCAG AA (>= 4.5:1) warning text color (distinct from decorative `status_warn`).
    pub text_warn: u32,
    /// WCAG AA (>= 4.5:1) accent/link text color (distinct from filled `accent_primary`).
    pub text_accent: u32,
    /// WCAG AA (>= 4.5:1) danger/error text color (distinct from decorative `status_danger`).
    pub text_danger: u32,
    pub accent_primary: u32,
    pub accent_active: u32,
    pub accent_disabled: u32,
    pub status_info: u32,
    pub status_ok: u32,
    pub status_warn: u32,
    pub status_danger: u32,
    pub status_uncertain: u32,
    pub border_subtle: u32,
    pub border_strong: u32,
    pub border_focus: u32,
}

impl DesignTokenHex {
    /// Coinbase Light palette (`DESIGN.md` default white canvas).
    pub const fn coinbase_light() -> Self {
        Self {
            surface_canvas: 0xffffff,
            surface_panel: 0xf7f7f7,
            surface_elevated: 0xffffff,
            surface_strong: 0xeef0f3,
            surface_user_bubble: 0xeef0f3,
            surface_code: 0xeef0f3,
            surface_sensitive: 0x0a0b0d,
            text_primary: 0x0a0b0d,
            text_secondary: 0x5b616e,
            text_muted: 0x7c828a,
            text_disabled: 0xa8acb3,
            text_inverse: 0xffffff,
            text_warn: 0x9a6700,
            text_accent: 0x0052ff,
            text_danger: 0xcf202f,
            accent_primary: 0x0052ff,
            accent_active: 0x003ecc,
            accent_disabled: 0xa8b8cc,
            status_info: 0x0052ff,
            status_ok: 0x05b169,
            status_warn: 0xf4b000,
            status_danger: 0xcf202f,
            status_uncertain: 0x0a0b0d,
            border_subtle: 0xeef0f3,
            border_strong: 0xdee1e6,
            border_focus: 0x0052ff,
        }
    }

    /// Coinbase Dark palette (`DESIGN.md` `#0a0b0d` dark canvas + `#16181c` elevated cards).
    pub const fn coinbase_dark() -> Self {
        Self {
            surface_canvas: 0x0a0b0d,
            surface_panel: 0x16181c,
            surface_elevated: 0x16181c,
            surface_strong: 0x22252b,
            surface_user_bubble: 0x22252b,
            surface_code: 0x22252b,
            surface_sensitive: 0x0a0b0d,
            text_primary: 0xffffff,
            text_secondary: 0xa8acb3,
            text_muted: 0x7c828a,
            text_disabled: 0xa8acb3,
            text_inverse: 0xffffff,
            text_warn: 0xf5b727,
            text_accent: 0x5c94ff,
            text_danger: 0xff6b74,
            accent_primary: 0x0052ff,
            accent_active: 0x003ecc,
            accent_disabled: 0xa8b8cc,
            status_info: 0x0052ff,
            status_ok: 0x05b169,
            status_warn: 0xf4b000,
            status_danger: 0xcf202f,
            status_uncertain: 0x0a0b0d,
            border_subtle: 0x22252b,
            border_strong: 0x32363f,
            border_focus: 0x0052ff,
        }
    }
}

/// GPUI-ready semantic `DesignTokens` derived strictly from [`DesignTokenHex`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DesignTokens {
    pub hex: DesignTokenHex,
    pub is_dark: bool,
    pub surface_canvas: Hsla,
    pub surface_panel: Hsla,
    pub surface_elevated: Hsla,
    pub surface_strong: Hsla,
    pub surface_user_bubble: Hsla,
    pub surface_code: Hsla,
    pub surface_sensitive: Hsla,
    pub text_primary: Hsla,
    pub text_secondary: Hsla,
    pub text_muted: Hsla,
    pub text_disabled: Hsla,
    pub text_inverse: Hsla,
    /// WCAG AA (>= 4.5:1) warning text color.
    pub text_warn: Hsla,
    /// WCAG AA (>= 4.5:1) accent/link text color.
    pub text_accent: Hsla,
    /// WCAG AA (>= 4.5:1) danger/error text color.
    pub text_danger: Hsla,
    pub accent_primary: Hsla,
    pub accent_active: Hsla,
    pub accent_disabled: Hsla,
    pub status_info: Hsla,
    pub status_ok: Hsla,
    pub status_warn: Hsla,
    pub status_danger: Hsla,
    pub status_uncertain: Hsla,
    pub border_subtle: Hsla,
    pub border_strong: Hsla,
    pub border_focus: Hsla,
}

impl DesignTokens {
    pub fn from_hex(hex: DesignTokenHex, is_dark: bool) -> Self {
        Self {
            hex,
            is_dark,
            surface_canvas: rgb(hex.surface_canvas).into(),
            surface_panel: rgb(hex.surface_panel).into(),
            surface_elevated: rgb(hex.surface_elevated).into(),
            surface_strong: rgb(hex.surface_strong).into(),
            surface_user_bubble: rgb(hex.surface_user_bubble).into(),
            surface_code: rgb(hex.surface_code).into(),
            surface_sensitive: rgb(hex.surface_sensitive).into(),
            text_primary: rgb(hex.text_primary).into(),
            text_secondary: rgb(hex.text_secondary).into(),
            text_muted: rgb(hex.text_muted).into(),
            text_disabled: rgb(hex.text_disabled).into(),
            text_inverse: rgb(hex.text_inverse).into(),
            text_warn: rgb(hex.text_warn).into(),
            text_accent: rgb(hex.text_accent).into(),
            text_danger: rgb(hex.text_danger).into(),
            accent_primary: rgb(hex.accent_primary).into(),
            accent_active: rgb(hex.accent_active).into(),
            accent_disabled: rgb(hex.accent_disabled).into(),
            status_info: rgb(hex.status_info).into(),
            status_ok: rgb(hex.status_ok).into(),
            status_warn: rgb(hex.status_warn).into(),
            status_danger: rgb(hex.status_danger).into(),
            status_uncertain: rgb(hex.status_uncertain).into(),
            border_subtle: rgb(hex.border_subtle).into(),
            border_strong: rgb(hex.border_strong).into(),
            border_focus: rgb(hex.border_focus).into(),
        }
    }

    pub fn coinbase_light() -> Self {
        Self::from_hex(DesignTokenHex::coinbase_light(), false)
    }

    pub fn coinbase_dark() -> Self {
        Self::from_hex(DesignTokenHex::coinbase_dark(), true)
    }

    pub fn for_window_appearance(appearance: WindowAppearance) -> Self {
        match appearance {
            WindowAppearance::Dark | WindowAppearance::VibrantDark => Self::coinbase_dark(),
            _ => Self::coinbase_light(),
        }
    }

    pub fn resolve(mode: AppearanceMode, window_appearance: WindowAppearance) -> Self {
        match mode {
            AppearanceMode::Light => Self::coinbase_light(),
            AppearanceMode::Dark => Self::coinbase_dark(),
            AppearanceMode::System => Self::for_window_appearance(window_appearance),
        }
    }

    /// Translucent text selection highlight derived from `accent_primary`.
    pub fn selection_bg(&self) -> Hsla {
        let mut c = self.accent_primary;
        c.a = if self.is_dark { 0.32 } else { 0.22 };
        c
    }
}

/// Compatibility alias for legacy callers referencing `Theme`.
pub type Theme = DesignTokens;

#[cfg(test)]
mod tests {
    use super::*;

    fn linearize_srgb(channel: u8) -> f64 {
        let c = f64::from(channel) / 255.0;
        if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
    }

    fn relative_luminance(hex: u32) -> f64 {
        let r = linearize_srgb(((hex >> 16) & 0xff) as u8);
        let g = linearize_srgb(((hex >> 8) & 0xff) as u8);
        let b = linearize_srgb((hex & 0xff) as u8);
        0.2126 * r + 0.7152 * g + 0.0722 * b
    }

    fn contrast_ratio(fg: u32, bg: u32) -> f64 {
        let l1 = relative_luminance(fg);
        let l2 = relative_luminance(bg);
        let (lighter, darker) = if l1 >= l2 { (l1, l2) } else { (l2, l1) };
        (lighter + 0.05) / (darker + 0.05)
    }

    #[test]
    fn wcag_aa_text_tokens_meet_4_5_contrast() {
        let light = DesignTokenHex::coinbase_light();
        assert_eq!(light.text_warn, 0x9a6700);
        assert_eq!(light.text_accent, 0x0052ff);
        assert_eq!(light.text_danger, 0xcf202f);

        for (label, fg) in [
            ("light.text_primary", light.text_primary),
            ("light.text_secondary", light.text_secondary),
            ("light.text_warn", light.text_warn),
            ("light.text_accent", light.text_accent),
            ("light.text_danger", light.text_danger),
        ] {
            for (bg_label, bg) in [("surface_canvas", light.surface_canvas), ("surface_panel", light.surface_panel)] {
                let ratio = contrast_ratio(fg, bg);
                assert!(ratio >= 4.5, "{label} (#{fg:06x}) on {bg_label} (#{bg:06x}) contrast {ratio:.2}:1 < 4.5:1");
            }
        }

        let dark = DesignTokenHex::coinbase_dark();
        assert_eq!(dark.text_warn, 0xf5b727);
        assert_eq!(dark.text_accent, 0x5c94ff);
        assert_eq!(dark.text_danger, 0xff6b74);

        for (label, fg) in [
            ("dark.text_primary", dark.text_primary),
            ("dark.text_secondary", dark.text_secondary),
            ("dark.text_warn", dark.text_warn),
            ("dark.text_accent", dark.text_accent),
            ("dark.text_danger", dark.text_danger),
        ] {
            for (bg_label, bg) in [
                ("surface_canvas", dark.surface_canvas),
                ("surface_panel", dark.surface_panel),
                ("surface_strong", dark.surface_strong),
            ] {
                let ratio = contrast_ratio(fg, bg);
                assert!(ratio >= 4.5, "{label} (#{fg:06x}) on {bg_label} (#{bg:06x}) contrast {ratio:.2}:1 < 4.5:1");
            }
        }
    }
}
