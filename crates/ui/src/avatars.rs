//! Pure vector pixel-style agent desk avatars for `AI 사무실` rooms (`UX-07`).
//!
//! Rendered on a crisp 16x16 logical pixel grid via GPUI `canvas` + `PathBuilder::fill()`.
//! Colors derive exclusively from semantic [`DesignTokens`] slots so Light and Dark modes
//! stay aligned with root `DESIGN.md` with zero external bitmaps and zero emoji codepoints.

use crate::tokens::DesignTokens;
use gpui::{AnyElement, Bounds, Hsla, IntoElement, ParentElement, PathBuilder, Pixels, Styled, canvas, div, point, px};
use pao_protocol::OfficeRoomStatus;

/// Logical grid dimension (16x16 crisp pixel blocks).
const GRID_SIZE: f32 = 16.0;

/// Preset `(avatar_key, display_label)` options exposed to Owner room create/edit forms.
pub const AVATAR_PRESET_KEYS: &[(&str, &str)] = &[
    ("blog-room", "블로그 팀"),
    ("browser-room", "브라우저 팀"),
    ("review-room", "검수 팀"),
    ("custom-1", "기획 팀"),
    ("custom-2", "자동화 팀"),
];

/// Preset `(avatar_key, display_label)` character archetypes for individual AI employees (`UX-11`).
pub const EMPLOYEE_AVATAR_PRESETS: &[(&str, &str)] = &[
    ("emp-writer", "문서 담당"),
    ("emp-coder", "개발 담당"),
    ("emp-browser", "웹 담당"),
    ("emp-analyst", "분석 담당"),
    ("emp-ops", "운영 담당"),
    ("emp-scout", "리서치 담당"),
];

/// Visual archetype rendered at the pixel desk for an AI Office room.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AvatarRole {
    /// Content & drafting desk with document sheet and pen accent.
    Blog,
    /// Browser automation desk with headset visor and globe/window accent.
    Browser,
    /// Verification & review desk with spectacles and check-badge accent.
    Review,
    /// Owner-created room desk with deterministic geometric badge variant.
    Custom(u8),
}

/// Maps a persisted room or employee `avatar_key` to its [`AvatarRole`] silhouette.
pub fn avatar_role_from_key(key: &str) -> AvatarRole {
    let normalized = key.trim().to_ascii_lowercase();
    if matches!(normalized.as_str(), "blog-room" | "blog" | "emp-writer") || normalized.starts_with("blog-") {
        return AvatarRole::Blog;
    }
    if matches!(normalized.as_str(), "browser-room" | "browser" | "emp-browser") || normalized.starts_with("browser-") {
        return AvatarRole::Browser;
    }
    if matches!(normalized.as_str(), "review-room" | "review" | "emp-analyst") || normalized.starts_with("review-") {
        return AvatarRole::Review;
    }
    if normalized == "emp-coder" {
        return AvatarRole::Custom(0);
    }
    if normalized == "emp-ops" {
        return AvatarRole::Custom(1);
    }
    if normalized == "emp-scout" {
        return AvatarRole::Custom(2);
    }
    if let Some(rest) = normalized.strip_prefix("custom-")
        && let Ok(idx) = rest.parse::<u8>()
    {
        return AvatarRole::Custom(idx);
    }
    let hash = normalized.bytes().fold(0u8, |acc, b| acc.wrapping_mul(31).wrapping_add(b));
    AvatarRole::Custom(hash % 3)
}

/// Renders a crisp 16x16 pixel-style vector character avatar for an AI employee (`UX-11`).
pub fn pixel_employee_avatar(
    key: &str,
    is_running: bool,
    needs_attention: bool,
    size_px: f32,
    t: &DesignTokens,
) -> AnyElement {
    let status = if needs_attention {
        OfficeRoomStatus::AwaitingReview
    } else if is_running {
        OfficeRoomStatus::Working
    } else {
        OfficeRoomStatus::Idle
    };
    pixel_room_avatar(key, status, size_px, t)
}

/// Maps [`OfficeRoomStatus`] to the semantic `DesignTokens` status LED color.
pub fn status_led_color(status: OfficeRoomStatus, t: &DesignTokens) -> Hsla {
    match status {
        OfficeRoomStatus::Working => t.status_ok,
        OfficeRoomStatus::AwaitingReview => t.status_warn,
        OfficeRoomStatus::Blocked => t.status_danger,
        OfficeRoomStatus::Idle => t.text_muted,
    }
}

/// A single axis-aligned filled block on the 16x16 logical pixel grid.
#[derive(Debug, Clone, Copy, PartialEq)]
struct PixelRect {
    x: u8,
    y: u8,
    w: u8,
    h: u8,
    color: Hsla,
}

impl PixelRect {
    const fn new(x: u8, y: u8, w: u8, h: u8, color: Hsla) -> Self {
        Self { x, y, w, h, color }
    }
}

fn build_avatar_pixels(role: AvatarRole, status: OfficeRoomStatus, t: &DesignTokens) -> Vec<PixelRect> {
    let led_color = status_led_color(status, t);
    let screen_activity_color = match status {
        OfficeRoomStatus::Idle => t.text_muted,
        _ => led_color,
    };

    let mut rects = Vec::with_capacity(32);

    // Subtle grounded floor strip along the bottom edge.
    rects.push(PixelRect::new(0, 13, 16, 3, t.surface_strong));

    // Agent head silhouette (hair cap + high-contrast face + eyes).
    rects.push(PixelRect::new(6, 2, 5, 1, t.text_primary));
    rects.push(PixelRect::new(5, 3, 7, 1, t.text_primary));
    rects.push(PixelRect::new(6, 4, 5, 3, t.surface_canvas));

    // Role-specific headgear / eyewear + torso accent color.
    let torso_accent = match role {
        AvatarRole::Blog => {
            rects.push(PixelRect::new(5, 4, 1, 2, t.text_primary));
            rects.push(PixelRect::new(7, 5, 1, 1, t.text_primary));
            rects.push(PixelRect::new(9, 5, 1, 1, t.text_primary));
            t.accent_primary
        }
        AvatarRole::Browser => {
            // Headset earcups + accent visor bar across eyes.
            rects.push(PixelRect::new(5, 4, 1, 2, t.accent_primary));
            rects.push(PixelRect::new(11, 4, 1, 2, t.accent_primary));
            rects.push(PixelRect::new(6, 5, 5, 1, t.accent_primary));
            rects.push(PixelRect::new(7, 5, 1, 1, t.surface_canvas));
            t.text_accent
        }
        AvatarRole::Review => {
            // Dual-frame spectacles + crisp eyes.
            rects.push(PixelRect::new(6, 4, 2, 1, t.accent_primary));
            rects.push(PixelRect::new(9, 4, 2, 1, t.accent_primary));
            rects.push(PixelRect::new(7, 5, 1, 1, t.text_primary));
            rects.push(PixelRect::new(9, 5, 1, 1, t.text_primary));
            t.status_ok
        }
        AvatarRole::Custom(variant) => {
            if variant % 3 == 2 {
                // Automation antenna pip on crown.
                rects.push(PixelRect::new(8, 1, 1, 1, t.accent_primary));
            }
            rects.push(PixelRect::new(7, 5, 1, 1, t.text_primary));
            rects.push(PixelRect::new(9, 5, 1, 1, t.text_primary));
            if variant % 3 == 1 { t.text_accent } else { t.accent_primary }
        }
    };

    // Neck + shoulders / torso + role lapel accent.
    rects.push(PixelRect::new(8, 7, 1, 1, t.text_muted));
    rects.push(PixelRect::new(5, 8, 7, 3, t.text_secondary));
    rects.push(PixelRect::new(8, 8, 1, 2, torso_accent));

    // Left desk monitor silhouette + live status screen bar.
    rects.push(PixelRect::new(1, 7, 4, 3, t.text_primary));
    rects.push(PixelRect::new(2, 8, 2, 1, t.surface_canvas));
    rects.push(PixelRect::new(2, 8, if status == OfficeRoomStatus::Idle { 1 } else { 2 }, 1, screen_activity_color));
    rects.push(PixelRect::new(2, 10, 2, 1, t.text_primary));

    // Right desk role accessory (x = 12..15, y = 6..11).
    match role {
        AvatarRole::Blog => {
            // Paper draft + diagonal pen tip.
            rects.push(PixelRect::new(12, 7, 3, 4, t.surface_canvas));
            rects.push(PixelRect::new(12, 7, 3, 1, t.border_strong));
            rects.push(PixelRect::new(13, 9, 1, 1, t.text_muted));
            rects.push(PixelRect::new(14, 6, 1, 2, t.accent_primary));
        }
        AvatarRole::Browser => {
            // Pixel browser window / globe silhouette.
            rects.push(PixelRect::new(12, 7, 3, 3, t.accent_primary));
            rects.push(PixelRect::new(13, 8, 1, 1, t.surface_canvas));
            rects.push(PixelRect::new(13, 10, 1, 1, t.border_strong));
        }
        AvatarRole::Review => {
            // Verification badge with pixel checkmark.
            rects.push(PixelRect::new(12, 7, 3, 4, t.surface_canvas));
            rects.push(PixelRect::new(12, 7, 3, 1, t.border_strong));
            rects.push(PixelRect::new(12, 9, 1, 1, t.status_ok));
            rects.push(PixelRect::new(13, 10, 1, 1, t.status_ok));
            rects.push(PixelRect::new(14, 8, 1, 2, t.status_ok));
        }
        AvatarRole::Custom(variant) => match variant % 3 {
            1 => {
                // Planning chart / sprint bars.
                rects.push(PixelRect::new(12, 9, 1, 2, t.text_accent));
                rects.push(PixelRect::new(13, 8, 1, 3, t.accent_primary));
                rects.push(PixelRect::new(14, 7, 1, 4, t.text_accent));
            }
            2 => {
                // Automation lightning / workflow zigzag.
                rects.push(PixelRect::new(13, 7, 2, 1, t.accent_primary));
                rects.push(PixelRect::new(12, 8, 2, 1, t.accent_primary));
                rects.push(PixelRect::new(13, 9, 2, 1, t.accent_primary));
                rects.push(PixelRect::new(12, 10, 2, 1, t.text_accent));
            }
            _ => {
                // Geometric diamond desk emblem.
                rects.push(PixelRect::new(13, 7, 1, 1, t.accent_primary));
                rects.push(PixelRect::new(12, 8, 3, 1, t.accent_primary));
                rects.push(PixelRect::new(13, 9, 1, 1, t.accent_primary));
                rects.push(PixelRect::new(13, 10, 1, 1, t.text_muted));
            }
        },
    }

    // Foreground desk tabletop, trim, and legs.
    rects.push(PixelRect::new(1, 11, 14, 1, t.border_strong));
    rects.push(PixelRect::new(1, 12, 14, 1, t.text_muted));
    rects.push(PixelRect::new(2, 13, 1, 2, t.text_muted));
    rects.push(PixelRect::new(13, 13, 1, 2, t.text_muted));

    // Top-right status indicator pixel LED dot (2x2 core with panel halo).
    rects.push(PixelRect::new(12, 0, 4, 4, t.surface_panel));
    rects.push(PixelRect::new(13, 1, 2, 2, led_color));

    rects
}

/// Renders a crisp pure-vector pixel-style agent desk avatar scaled to `size` logical pixels.
pub fn pixel_room_avatar(avatar_key: &str, status: OfficeRoomStatus, size: f32, t: &DesignTokens) -> AnyElement {
    let role = avatar_role_from_key(avatar_key);
    let rects = build_avatar_pixels(role, status, t);
    let tile_size = px(size.max(16.0));
    let corner_radius = px((size * 0.22).clamp(6.0, 12.0));

    div()
        .w(tile_size)
        .h(tile_size)
        .flex_shrink_0()
        .rounded(corner_radius)
        .bg(t.surface_panel)
        .border_1()
        .border_color(t.border_subtle)
        .overflow_hidden()
        .child(
            canvas(
                move |_bounds, _window, _cx| {},
                move |bounds: Bounds<Pixels>, _, window, _cx| {
                    let bw = f32::from(bounds.size.width);
                    let bh = f32::from(bounds.size.height);
                    let side = bw.min(bh);
                    let unit = side / GRID_SIZE;
                    if unit <= 0.0 {
                        return;
                    }
                    let ox = f32::from(bounds.origin.x) + (bw - side) * 0.5;
                    let oy = f32::from(bounds.origin.y) + (bh - side) * 0.5;

                    for rect in &rects {
                        let x0 = ox + f32::from(rect.x) * unit;
                        let y0 = oy + f32::from(rect.y) * unit;
                        let x1 = ox + f32::from(rect.x + rect.w) * unit;
                        let y1 = oy + f32::from(rect.y + rect.h) * unit;

                        let mut builder = PathBuilder::fill();
                        builder.move_to(point(px(x0), px(y0)));
                        builder.line_to(point(px(x1), px(y0)));
                        builder.line_to(point(px(x1), px(y1)));
                        builder.line_to(point(px(x0), px(y1)));
                        builder.close();
                        if let Ok(path) = builder.build() {
                            window.paint_path(path, rect.color);
                        }
                    }
                },
            )
            .size_full(),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn avatar_role_from_key_maps_defaults_and_custom_keys() {
        assert_eq!(avatar_role_from_key("blog-room"), AvatarRole::Blog);
        assert_eq!(avatar_role_from_key("BLOG"), AvatarRole::Blog);
        assert_eq!(avatar_role_from_key("browser-room"), AvatarRole::Browser);
        assert_eq!(avatar_role_from_key("review-room"), AvatarRole::Review);
        assert_eq!(avatar_role_from_key("custom-1"), AvatarRole::Custom(1));
        assert_eq!(avatar_role_from_key("custom-2"), AvatarRole::Custom(2));
        assert!(matches!(avatar_role_from_key("ops-room"), AvatarRole::Custom(_)));

        for (key, label) in AVATAR_PRESET_KEYS {
            assert!(!key.is_empty());
            assert!(!label.is_empty());
            let _ = avatar_role_from_key(key);
        }
        for (key, label) in EMPLOYEE_AVATAR_PRESETS {
            assert!(!key.is_empty());
            assert!(!label.is_empty());
            let _ = avatar_role_from_key(key);
        }
        assert_eq!(avatar_role_from_key("emp-writer"), AvatarRole::Blog);
        assert_eq!(avatar_role_from_key("emp-browser"), AvatarRole::Browser);
        assert_eq!(avatar_role_from_key("emp-analyst"), AvatarRole::Review);
        assert_eq!(avatar_role_from_key("emp-coder"), AvatarRole::Custom(0));
    }

    #[test]
    fn status_led_colors_bind_strictly_to_design_tokens() {
        for tokens in [DesignTokens::coinbase_light(), DesignTokens::coinbase_dark()] {
            assert_eq!(status_led_color(OfficeRoomStatus::Working, &tokens), tokens.status_ok);
            assert_eq!(status_led_color(OfficeRoomStatus::AwaitingReview, &tokens), tokens.status_warn);
            assert_eq!(status_led_color(OfficeRoomStatus::Blocked, &tokens), tokens.status_danger);
            assert_eq!(status_led_color(OfficeRoomStatus::Idle, &tokens), tokens.text_muted);
        }
    }

    #[test]
    fn pixel_grid_stays_in_bounds_and_roles_are_distinct() {
        let light = DesignTokens::coinbase_light();
        let dark = DesignTokens::coinbase_dark();
        let roles = [
            AvatarRole::Blog,
            AvatarRole::Browser,
            AvatarRole::Review,
            AvatarRole::Custom(0),
            AvatarRole::Custom(1),
            AvatarRole::Custom(2),
        ];
        let statuses = [
            OfficeRoomStatus::Idle,
            OfficeRoomStatus::Working,
            OfficeRoomStatus::AwaitingReview,
            OfficeRoomStatus::Blocked,
        ];

        for tokens in [light, dark] {
            let mut snapshots = Vec::new();
            for role in roles {
                for status in statuses {
                    let rects = build_avatar_pixels(role, status, &tokens);
                    assert!(!rects.is_empty());
                    for r in &rects {
                        assert!(r.w > 0 && r.h > 0);
                        assert!(r.x + r.w <= 16, "rect out of X bounds: {r:?}");
                        assert!(r.y + r.h <= 16, "rect out of Y bounds: {r:?}");
                    }
                }
                snapshots.push(build_avatar_pixels(role, OfficeRoomStatus::Working, &tokens));
            }
            for i in 0..snapshots.len() {
                for j in (i + 1)..snapshots.len() {
                    assert_ne!(snapshots[i], snapshots[j], "roles {i} and {j} must render distinct silhouettes");
                }
            }
        }
    }

    #[test]
    fn avatars_source_contains_zero_forbidden_emojis() {
        for (line_no, line) in include_str!("avatars.rs").lines().enumerate() {
            for ch in line.chars() {
                let cp = ch as u32;
                assert!(
                    !((0x1F300..=0x1FAFF).contains(&cp) || (0x2600..=0x27BF).contains(&cp) || cp == 0xFE0F),
                    "forbidden emoji U+{cp:04X} in avatars.rs:{}",
                    line_no + 1
                );
            }
        }
    }
}
