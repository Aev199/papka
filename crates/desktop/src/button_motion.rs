//! Small retained hover-color transitions for button backgrounds.

use std::time::Instant;
#[cfg(test)]
use std::time::Duration;

use gpui::{App, ElementId, IntoElement, ParentElement, RenderOnce, Styled, Window, canvas, div, px, rgb};

#[cfg(test)]
const HOVER_TIME: Duration = crate::motion_policy::HOVER;

/// Paint a button's normal/hover background without taking over its input
/// handling. `None` keeps the normal state transparent (for icon buttons).
pub(crate) fn background(id: ElementId, normal: Option<u32>, hover: u32) -> impl IntoElement {
    ButtonBackground { id, normal, hover }
}

/// Animated settings toggle switch: slides the knob and blends track/knob
/// colours over `TRANSIENT_MS` without animating on initial mount or reopened session.
pub(crate) fn toggle_switch(id: ElementId, session: u64, on: bool) -> impl IntoElement {
    ToggleSwitch { id, session, on }
}

#[derive(IntoElement)]
struct ButtonBackground {
    id: ElementId,
    normal: Option<u32>,
    hover: u32,
}

#[derive(IntoElement)]
struct ToggleSwitch {
    id: ElementId,
    session: u64,
    on: bool,
}

#[derive(Default)]
struct SwitchMotion {
    session: u64,
    initialized: bool,
    tween: crate::motion_policy::Tween,
}

impl SwitchMotion {
    fn sample(&mut self, session: u64, on: bool, now: Instant, animate: bool) -> (f32, bool) {
        if self.session != session {
            self.session = session;
            self.initialized = false;
        }
        let target = if on { 1. } else { 0. };
        let instant = !self.initialized || !animate;
        self.initialized = true;
        let (value, active) = self.tween.sample(target, instant, now, crate::motion::TRANSIENT_MS);
        (value.clamp(0., 1.), active)
    }
}

#[derive(Clone, Copy)]
struct Tween {
    from: f32,
    to: f32,
    current: f32,
    target_hovered: bool,
    started: Instant,
}

impl Tween {
    fn new() -> Self {
        Self { from: 0., to: 0., current: 0., target_hovered: false, started: Instant::now() }
    }

    fn sample(&mut self, hovered: bool, now: Instant, animate: bool) -> (f32, bool) {
        let requested = if hovered { 1. } else { 0. };
        if !animate {
            self.target_hovered = hovered;
            self.from = requested;
            self.to = requested;
            self.current = requested;
            return (self.current, false);
        }

        if self.from == self.to && self.target_hovered == hovered && self.to == requested {
            return (self.current, false);
        }

        let span = crate::motion_policy::diagnostic_span(crate::motion_policy::review_clocks().0);
        if self.target_hovered != hovered || self.to != requested {
            // The pointer can reverse between frames. Evaluate the old curve
            // at the event's time rather than reusing the previous frame.
            let t = (now.saturating_duration_since(self.started).as_secs_f32()
                / span.as_secs_f32()).clamp(0., 1.);
            self.current = self.from + (self.to - self.from) * crate::motion::smoothstep(t);
            self.from = self.current;
            self.to = requested;
            self.target_hovered = hovered;
            self.started = now;
        }

        let t = (now.saturating_duration_since(self.started).as_secs_f32() / span.as_secs_f32()).clamp(0., 1.);
        let eased = crate::motion::smoothstep(t);
        self.current = self.from + (self.to - self.from) * eased;
        if t >= 1. { self.from = self.to; self.current = self.to; }
        (self.current, t < 1.)
    }
}

impl RenderOnce for ButtonBackground {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = window.use_keyed_state(self.id, cx, |_, _| Tween::new());
        let (normal, hover) = (self.normal, self.hover);
        canvas(
            move |bounds, window, cx| {
                let hovered = bounds.contains(&window.mouse_position());
                let now = Instant::now();
                let (amount, moving) = state.update(cx, |tween, _| {
                    tween.sample(hovered, now, crate::theme::animations())
                });
                if moving { window.request_animation_frame(); }
                (normal, hover, amount)
            },
            move |bounds, (normal, hover, amount), window, _| {
                let color = normal.map(|normal| crate::palette::mix(normal, hover, amount)).unwrap_or(hover);
                if normal.is_some() {
                    window.paint_quad(gpui::fill(bounds, gpui::rgb(color)).corner_radii(px(crate::ui_tokens::CONTROL_RADIUS)));
                } else {
                    let alpha = (amount * 255.).round() as u32;
                    if alpha > 0 {
                        window.paint_quad(gpui::fill(bounds, gpui::rgba((color << 8) | alpha)).corner_radii(px(crate::ui_tokens::CONTROL_RADIUS)));
                    }
                }
            },
        ).size_full()
    }
}

impl RenderOnce for ToggleSwitch {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let session = self.session;
        let state = window.use_keyed_state(self.id, cx, |_, _| SwitchMotion::default());
        let now = Instant::now();
        let (t, moving) = state.update(cx, |motion, _| {
            motion.sample(session, self.on, now, crate::theme::animations())
        });
        if moving { window.request_animation_frame(); }
        let track_fill = crate::palette::mix(
            crate::theme::themed(crate::palette::PANEL),
            crate::theme::themed(crate::palette::SELECTED),
            t,
        );
        let track_border = crate::palette::mix(
            crate::theme::themed(crate::palette::BORDER_STRONG),
            crate::theme::themed(crate::palette::SELECTED),
            t,
        );
        let knob_color = crate::palette::mix(
            crate::theme::themed(crate::palette::TEXT_MUTED),
            crate::theme::themed(crate::palette::SELECTION_TEXT),
            t,
        );
        let knob_size = 10. + 2. * t;
        let knob_x = 2. + 13. * t;
        let knob_y = (14. - knob_size) * 0.5;
        div().w(px(30.)).h(px(16.)).flex_none().rounded_full().relative()
            .bg(rgb(track_fill)).border_1().border_color(rgb(track_border))
            .child(div().absolute().left(px(knob_x)).top(px(knob_y))
                .size(px(knob_size)).rounded_full().bg(rgb(knob_color)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tween_starts_from_current_color_and_lands_exactly() {
        let start = Instant::now();
        let mut tween = Tween::new();
        assert_eq!(tween.sample(true, start, true), (0., true));
        let half_time = start + HOVER_TIME / 2;
        let (middle, moving) = tween.sample(true, half_time, true);
        assert!(moving);
        assert!((middle - 0.5).abs() < f32::EPSILON);

        let reverse = half_time + Duration::from_millis(10);
        let (before_reverse, _) = tween.sample(true, reverse, true);
        let (reversed, moving) = tween.sample(false, reverse, true);
        assert_eq!(reversed, before_reverse);
        assert!(moving);
        let (landed, moving) = tween.sample(false, reverse + HOVER_TIME, true);
        assert_eq!(landed, 0.);
        assert!(!moving);
    }

    #[test]
    fn reversing_between_frames_uses_the_actual_interpolated_value() {
        let start = Instant::now();
        let mut tween = Tween::new();
        tween.sample(true, start, true);
        let (value, moving) = tween.sample(false, start + HOVER_TIME / 2, true);
        assert!((value - 0.5).abs() < 0.001 && moving);
        assert_eq!(tween.sample(false, start + HOVER_TIME * 2, true), (0., false));
    }

    #[test]
    fn disabled_animation_uses_the_target_color_immediately() {
        let mut tween = Tween::new();
        let (amount, moving) = tween.sample(true, Instant::now(), false);
        assert_eq!(amount, 1.);
        assert!(!moving);
    }

    #[test]
    fn switch_mounts_settled_and_reverses_mid_toggle() {
        let start = Instant::now();
        let mut motion = SwitchMotion::default();
        assert_eq!(motion.sample(1, true, start, true), (1., false));
        let (begin, moving) = motion.sample(1, false, start, true);
        assert_eq!(begin, 1.);
        assert!(moving);
        let mid = start + Duration::from_millis(crate::motion::TRANSIENT_MS / 2);
        let (half, moving) = motion.sample(1, false, mid, true);
        assert!(moving && half > 0. && half < 1.);
        let (reversed, moving) = motion.sample(1, true, mid, true);
        assert!((reversed - half).abs() < 0.001 && moving);
        assert_eq!(motion.sample(1, true, mid + Duration::from_millis(crate::motion::TRANSIENT_MS), true), (1., false));
        assert_eq!(motion.sample(1, false, mid + Duration::from_millis(crate::motion::TRANSIENT_MS), false), (0., false));
        // Reopening Settings (new session) snaps without animating from stale state.
        assert_eq!(motion.sample(2, true, mid + Duration::from_millis(crate::motion::TRANSIENT_MS), true), (1., false));
    }
}
