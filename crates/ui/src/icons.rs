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
            }
        },
    )
    .w(icon_size)
    .h(icon_size)
    .flex_shrink_0()
}
