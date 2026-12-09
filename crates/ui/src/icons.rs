//! Lucide-style geometric vector icons rendered via GPUI `canvas` + `PathBuilder`.
//!
//! Works across macOS, iOS, and Android without external asset bundles or emoji codepoints.

use gpui::{Bounds, Hsla, IntoElement, PathBuilder, Pixels, Styled, canvas, point, px};

/// Lucide icon variants used across the PAO navigation, prompts, and chat controls.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LucideIcon {
    /// Home (`home`).
    Home,
    /// Hamburger menu (`menu`).
    Menu,
    /// Chat (`message-square`).
    MessageSquare,
    /// Approvals (`shield-check`).
    ShieldCheck,
    /// Browser spectate (`eye`).
    Eye,
    /// Artifacts (`folder`).
    Folder,
    /// Admin / management (`sliders-horizontal`).
    Sliders,
    /// My settings (`settings`).
    Settings,
    /// Pinned prompt (`pin`).
    Pin,
    /// Unpinned prompt (`pin-off`).
    PinOff,
    /// Scroll to bottom (`arrow-down`).
    ArrowDown,
    /// Model selector dropdown (`chevron-down`).
    ChevronDown,
    /// Open dropdown indicator (`chevron-up`).
    ChevronUp,
    /// Dismiss / clear (`x`).
    X,
    /// Stop generation (`square`).
    StopSquare,
    /// AI Office (`building-2`, `UX-03@2`).
    Building2,
    /// Completed subtask / confirm (`check-circle`).
    CheckCircle,
    /// Open subtask (`circle`).
    Circle,
    /// Scheduled jobs / timestamps (`clock`).
    Clock,
    /// Add room / subtask / schedule (`plus`).
    Plus,
    /// Undo subtask (`rotate-ccw`).
    RotateCcw,
    /// Delete subtask / room / schedule (`trash-2`).
    Trash2,
    /// Run schedule / workflow (`play`).
    Play,
    /// Edit room / skill assignment (`edit-3`).
    Edit3,
    /// Open artifact / draft (`file-text`).
    FileText,
    /// Live activity feed (`activity`).
    Activity,
    /// Duplicate / copy employee or item (`copy`).
    Copy,
}

/// Renders a Lucide vector icon scaled to `size` (in logical pixels) using `color`.
pub fn lucide_icon(icon: LucideIcon, size: f32, color: Hsla) -> impl IntoElement {
    let icon_size = px(size);
    canvas(
        move |_bounds, _window, _cx| {},
        move |bounds: Bounds<Pixels>, _, window, _cx| {
            let s = f32::from(bounds.size.width).min(f32::from(bounds.size.height)) / 24.0;
            let ox = f32::from(bounds.origin.x);
            let oy = f32::from(bounds.origin.y);
            let pt = |x: f32, y: f32| point(px(ox + x * s), px(oy + y * s));
            let stroke_w = px((2.0 * s).max(1.25));

            let mut draw_polyline = |pts: &[(f32, f32)], closed: bool| {
                if pts.len() < 2 {
                    return;
                }
                let mut builder = PathBuilder::stroke(stroke_w);
                builder.move_to(pt(pts[0].0, pts[0].1));
                for &(x, y) in &pts[1..] {
                    builder.line_to(pt(x, y));
                }
                if closed {
                    builder.close();
                }
                if let Ok(path) = builder.build() {
                    window.paint_path(path, color);
                }
            };

            let arc_points = |cx: f32, cy: f32, r: f32, start_deg: f32, end_deg: f32, segments: usize, closed: bool| {
                let count = if closed { segments } else { segments + 1 };
                (0..count)
                    .map(|i| {
                        let t = i as f32 / segments as f32;
                        let rad = (start_deg + (end_deg - start_deg) * t).to_radians();
                        (cx + r * rad.cos(), cy + r * rad.sin())
                    })
                    .collect::<Vec<_>>()
            };

            match icon {
                LucideIcon::Home => {
                    draw_polyline(&[(3.0, 10.5), (12.0, 3.0), (21.0, 10.5)], false);
                    draw_polyline(&[(5.0, 9.5), (5.0, 20.0), (19.0, 20.0), (19.0, 9.5)], false);
                    draw_polyline(&[(9.5, 20.0), (9.5, 13.5), (14.5, 13.5), (14.5, 20.0)], false);
                }
                LucideIcon::Menu => {
                    draw_polyline(&[(4.0, 6.0), (20.0, 6.0)], false);
                    draw_polyline(&[(4.0, 12.0), (20.0, 12.0)], false);
                    draw_polyline(&[(4.0, 18.0), (20.0, 18.0)], false);
                }
                LucideIcon::MessageSquare => {
                    draw_polyline(&[(4.0, 5.0), (20.0, 5.0), (20.0, 16.0), (9.0, 16.0), (4.0, 20.0)], true);
                }
                LucideIcon::ShieldCheck => {
                    draw_polyline(
                        &[(12.0, 3.0), (19.0, 6.0), (19.0, 12.0), (12.0, 21.0), (5.0, 12.0), (5.0, 6.0)],
                        true,
                    );
                    draw_polyline(&[(9.0, 12.0), (11.2, 14.2), (15.5, 9.8)], false);
                }
                LucideIcon::Eye => {
                    draw_polyline(
                        &[
                            (2.5, 12.0),
                            (6.5, 7.0),
                            (12.0, 6.0),
                            (17.5, 7.0),
                            (21.5, 12.0),
                            (17.5, 17.0),
                            (12.0, 18.0),
                            (6.5, 17.0),
                        ],
                        true,
                    );
                    draw_polyline(&[(12.0, 9.5), (14.5, 12.0), (12.0, 14.5), (9.5, 12.0)], true);
                }
                LucideIcon::Folder => {
                    draw_polyline(&[(3.0, 6.0), (9.5, 6.0), (11.5, 8.5), (21.0, 8.5), (21.0, 19.0), (3.0, 19.0)], true);
                }
                LucideIcon::Sliders => {
                    draw_polyline(&[(4.0, 7.0), (20.0, 7.0)], false);
                    draw_polyline(&[(9.0, 5.0), (9.0, 9.0)], false);
                    draw_polyline(&[(4.0, 12.0), (20.0, 12.0)], false);
                    draw_polyline(&[(15.0, 10.0), (15.0, 14.0)], false);
                    draw_polyline(&[(4.0, 17.0), (20.0, 17.0)], false);
                    draw_polyline(&[(11.0, 15.0), (11.0, 19.0)], false);
                }
                LucideIcon::Settings => {
                    draw_polyline(&[(12.0, 8.5), (15.5, 12.0), (12.0, 15.5), (8.5, 12.0)], true);
                    draw_polyline(&[(12.0, 3.0), (12.0, 6.0)], false);
                    draw_polyline(&[(12.0, 18.0), (12.0, 21.0)], false);
                    draw_polyline(&[(3.0, 12.0), (6.0, 12.0)], false);
                    draw_polyline(&[(18.0, 12.0), (21.0, 12.0)], false);
                    draw_polyline(&[(5.6, 5.6), (7.8, 7.8)], false);
                    draw_polyline(&[(16.2, 16.2), (18.4, 18.4)], false);
                    draw_polyline(&[(18.4, 5.6), (16.2, 7.8)], false);
                    draw_polyline(&[(7.8, 16.2), (5.6, 18.4)], false);
                }
                LucideIcon::Pin => {
                    draw_polyline(&[(9.0, 4.0), (15.0, 4.0)], false);
                    draw_polyline(
                        &[(10.0, 4.0), (10.0, 10.0), (6.5, 14.0), (17.5, 14.0), (14.0, 10.0), (14.0, 4.0)],
                        true,
                    );
                    draw_polyline(&[(12.0, 14.0), (12.0, 21.0)], false);
                }
                LucideIcon::PinOff => {
                    draw_polyline(&[(9.0, 4.0), (15.0, 4.0)], false);
                    draw_polyline(&[(6.5, 14.0), (17.5, 14.0)], false);
                    draw_polyline(&[(12.0, 14.0), (12.0, 21.0)], false);
                    draw_polyline(&[(4.0, 4.0), (20.0, 20.0)], false);
                }
                LucideIcon::ArrowDown => {
                    draw_polyline(&[(12.0, 5.0), (12.0, 19.0)], false);
                    draw_polyline(&[(6.0, 13.0), (12.0, 19.0), (18.0, 13.0)], false);
                }
                LucideIcon::ChevronDown => {
                    draw_polyline(&[(6.0, 9.0), (12.0, 15.0), (18.0, 9.0)], false);
                }
                LucideIcon::ChevronUp => {
                    draw_polyline(&[(6.0, 15.0), (12.0, 9.0), (18.0, 15.0)], false);
                }
                LucideIcon::X => {
                    draw_polyline(&[(6.0, 6.0), (18.0, 18.0)], false);
                    draw_polyline(&[(18.0, 6.0), (6.0, 18.0)], false);
                }
                LucideIcon::StopSquare => {
                    draw_polyline(&[(6.0, 6.0), (18.0, 6.0), (18.0, 18.0), (6.0, 18.0)], true);
                }
                LucideIcon::Building2 => {
                    draw_polyline(&[(6.0, 21.0), (6.0, 3.0), (18.0, 3.0), (18.0, 21.0)], true);
                    draw_polyline(&[(6.0, 12.0), (2.5, 12.0), (2.5, 21.0), (6.0, 21.0)], false);
                    draw_polyline(&[(18.0, 9.0), (21.5, 9.0), (21.5, 21.0), (18.0, 21.0)], false);
                    draw_polyline(&[(10.0, 7.0), (14.0, 7.0)], false);
                    draw_polyline(&[(10.0, 11.5), (14.0, 11.5)], false);
                    draw_polyline(&[(10.0, 16.0), (14.0, 16.0)], false);
                }
                LucideIcon::CheckCircle => {
                    draw_polyline(&arc_points(12.0, 12.0, 9.0, 0.0, 360.0, 16, true), true);
                    draw_polyline(&[(8.5, 12.2), (11.0, 14.7), (15.8, 9.5)], false);
                }
                LucideIcon::Circle => {
                    draw_polyline(&arc_points(12.0, 12.0, 9.0, 0.0, 360.0, 16, true), true);
                }
                LucideIcon::Clock => {
                    draw_polyline(&arc_points(12.0, 12.0, 9.0, 0.0, 360.0, 16, true), true);
                    draw_polyline(&[(12.0, 7.0), (12.0, 12.0), (15.5, 14.0)], false);
                }
                LucideIcon::Plus => {
                    draw_polyline(&[(12.0, 5.0), (12.0, 19.0)], false);
                    draw_polyline(&[(5.0, 12.0), (19.0, 12.0)], false);
                }
                LucideIcon::RotateCcw => {
                    draw_polyline(&arc_points(12.0, 12.0, 8.5, 208.0, 505.0, 14, false), false);
                    draw_polyline(&[(4.5, 3.5), (4.5, 8.0), (9.0, 8.0)], false);
                }
                LucideIcon::Trash2 => {
                    draw_polyline(&[(3.5, 6.0), (20.5, 6.0)], false);
                    draw_polyline(&[(8.5, 6.0), (8.5, 3.5), (15.5, 3.5), (15.5, 6.0)], false);
                    draw_polyline(&[(5.5, 6.0), (6.5, 20.5), (17.5, 20.5), (18.5, 6.0)], false);
                    draw_polyline(&[(10.0, 10.5), (10.0, 16.5)], false);
                    draw_polyline(&[(14.0, 10.5), (14.0, 16.5)], false);
                }
                LucideIcon::Play => {
                    draw_polyline(&[(6.5, 4.5), (19.5, 12.0), (6.5, 19.5)], true);
                }
                LucideIcon::Edit3 => {
                    draw_polyline(&[(12.0, 20.0), (20.5, 20.0)], false);
                    draw_polyline(&[(16.5, 3.5), (20.5, 7.5), (8.5, 19.5), (4.0, 20.0), (4.5, 15.5)], true);
                }
                LucideIcon::FileText => {
                    draw_polyline(&[(6.0, 3.0), (14.0, 3.0), (19.0, 8.0), (19.0, 21.0), (6.0, 21.0)], true);
                    draw_polyline(&[(14.0, 3.0), (14.0, 8.0), (19.0, 8.0)], false);
                    draw_polyline(&[(9.0, 12.5), (16.0, 12.5)], false);
                    draw_polyline(&[(9.0, 16.5), (16.0, 16.5)], false);
                }
                LucideIcon::Activity => {
                    draw_polyline(
                        &[(3.0, 12.0), (7.0, 12.0), (9.5, 4.5), (14.5, 19.5), (17.0, 12.0), (21.0, 12.0)],
                        false,
                    );
                }
                LucideIcon::Copy => {
                    draw_polyline(&[(9.0, 9.0), (20.0, 9.0), (20.0, 20.0), (9.0, 20.0)], true);
                    draw_polyline(&[(5.0, 15.0), (4.0, 15.0), (4.0, 4.0), (15.0, 4.0), (15.0, 5.0)], false);
                }
            }
        },
    )
    .w(icon_size)
    .h(icon_size)
    .flex_shrink_0()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ai_office_lucide_icons_are_available_and_zero_emoji() {
        let office_icons = [
            LucideIcon::Building2,
            LucideIcon::CheckCircle,
            LucideIcon::Circle,
            LucideIcon::Clock,
            LucideIcon::Plus,
            LucideIcon::RotateCcw,
            LucideIcon::Trash2,
            LucideIcon::Play,
            LucideIcon::Edit3,
            LucideIcon::FileText,
            LucideIcon::Activity,
            LucideIcon::Copy,
        ];
        for (i, a) in office_icons.iter().enumerate() {
            for (j, b) in office_icons.iter().enumerate() {
                if i != j {
                    assert_ne!(a, b);
                }
            }
        }
        for (line_no, line) in include_str!("icons.rs").lines().enumerate() {
            for ch in line.chars() {
                let cp = ch as u32;
                assert!(
                    !((0x1F300..=0x1FAFF).contains(&cp) || (0x2600..=0x27BF).contains(&cp) || cp == 0xFE0F),
                    "forbidden emoji U+{cp:04X} in icons.rs:{}",
                    line_no + 1
                );
            }
        }
    }
}
