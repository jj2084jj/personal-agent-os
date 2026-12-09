//! iOS-grade spring physics & smooth motion presets built on GPUI's native
//! [`SpringConfig`], [`SpringAnimation`], and [`Animation`] engine.
//!
//! All animations rendered via GPUI's `AnimationExt::with_spring` / `with_animation`
//! automatically respect [`gpui::App::reduce_motion`]: when Reduce Motion is enabled,
//! oneshot transitions jump directly to their settled end state without scheduling frames.

use std::time::Duration;

use gpui::{Animation, SpringAnimation, SpringConfig, ease_out_quint, pulsating_between};

/// iOS UISpringTimingParameters-equivalent preset for mobile side drawers (`response ≈ 0.34s`, `ζ ≈ 0.88`).
pub const SPRING_DRAWER: SpringConfig = SpringConfig::new(340.0, 32.5, 1.0);

/// Snappy iOS popover/select spring (`response ≈ 0.24s`, `ζ ≈ 0.90`).
pub const SPRING_POPOVER: SpringConfig = SpringConfig::new(685.0, 47.0, 1.0);

/// Crisp iOS toast entrance spring (`response ≈ 0.28s`, `ζ ≈ 0.86`).
pub const SPRING_TOAST: SpringConfig = SpringConfig::new(500.0, 38.5, 1.0);

/// Subtle utility control reveal spring (scroll-to-bottom FAB, inline reveals).
pub const SPRING_SUBTLE: SpringConfig = SpringConfig::new(600.0, 44.0, 1.0);

/// Returns a `0.0 -> 1.0` spring animation for the mobile slide-over drawer and backdrop.
pub fn spring_drawer() -> SpringAnimation<f32> {
    SpringAnimation::new(SPRING_DRAWER).to(1.0).from(0.0)
}

/// Returns a `0.0 -> 1.0` spring animation for floating select popovers.
pub fn spring_popover() -> SpringAnimation<f32> {
    SpringAnimation::new(SPRING_POPOVER).to(1.0).from(0.0)
}

/// Returns a `0.0 -> 1.0` spring animation for floating toast banners.
pub fn spring_toast() -> SpringAnimation<f32> {
    SpringAnimation::new(SPRING_TOAST).to(1.0).from(0.0)
}

/// Returns a `0.0 -> 1.0` spring animation for subtle floating controls.
pub fn spring_subtle() -> SpringAnimation<f32> {
    SpringAnimation::new(SPRING_SUBTLE).to(1.0).from(0.0)
}

/// Smooth ease-out fade animation for lightweight transitions.
pub fn fade_in(ms: u64) -> Animation {
    Animation::new(Duration::from_millis(ms)).with_easing(ease_out_quint())
}

/// Repeating gentle opacity pulse for AI thinking / streaming / active tool indicators.
pub fn thinking_pulse() -> Animation {
    Animation::new(Duration::from_millis(1200)).repeat().with_easing(pulsating_between(0.25, 1.0))
}

/// Repeating calm pulse for offline reconnection status dots.
pub fn reconnect_pulse() -> Animation {
    Animation::new(Duration::from_millis(1500)).repeat().with_easing(pulsating_between(0.30, 1.0))
}

/// Repeating shimmer-like opacity pulse for loading skeleton placeholders.
pub fn skeleton_pulse() -> Animation {
    Animation::new(Duration::from_millis(1400)).repeat().with_easing(pulsating_between(0.40, 0.85))
}

/// Unified top slide-down notification display duration (5 seconds) and exit slide duration.
pub const TOP_NOTIFICATION_DURATION_MS: u64 = 5_000;
pub const TOP_NOTIFICATION_EXIT_MS: u64 = 240;

/// Smooth upward slide-out animation for top notifications before removal.
pub fn toast_slide_up() -> Animation {
    Animation::new(Duration::from_millis(TOP_NOTIFICATION_EXIT_MS)).with_easing(ease_out_quint())
}

/// Returns the unified 5-second auto-dismiss duration for top slide-down notifications.
pub fn toast_duration_ms(_message: &str) -> u64 {
    TOP_NOTIFICATION_DURATION_MS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spring_presets_are_well_damped_ios_curves() {
        for cfg in [SPRING_DRAWER, SPRING_POPOVER, SPRING_TOAST, SPRING_SUBTLE] {
            let (omega, zeta) = cfg.canonical();
            assert!(omega > 10.0, "natural frequency should be responsive: {omega}");
            assert!(
                (0.80..=1.0).contains(&zeta),
                "damping ratio should stay smoothly near-critical (iOS feel): {zeta}"
            );
        }
    }

    #[test]
    fn toast_duration_is_uniform_five_seconds() {
        assert_eq!(toast_duration_ms("복사됨"), 5_000);
        assert_eq!(toast_duration_ms("업로드 완료"), 5_000);
        assert_eq!(toast_duration_ms(&"가".repeat(200)), 5_000);
    }
}
