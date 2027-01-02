//! Retained height and chevron motion for collapsible sections.
use std::time::Instant;

use gpui::{
    prelude::*, App, AnyElement, ElementId, IntoElement, RenderOnce, Styled, Svg, Window, div, px,
};

const DURATION_MS: u64 = crate::motion::DISCLOSURE_MS;

/// Clip content while its accordion height moves. Content stays rendered through closing.
pub(crate) fn reveal(
    id: ElementId,
    open: bool,
    height: f32,
    content: AnyElement,
) -> impl IntoElement {
    Reveal {
        id,
        open,
        height: height.max(0.),
        content,
    }
}

/// Rotate a chevron through a quarter turn as the disclosure opens.
pub(crate) fn chevron(id: ElementId, open: bool, content: Svg) -> impl IntoElement {
    Chevron { id, open, content }
}

/// Gentle opacity entrance when a keyed surface mounts or its `generation` advances.
/// Keeps layout geometry unchanged and stops requesting frames once settled.
pub(crate) fn fade_in(id: ElementId, generation: u64, content: AnyElement) -> impl IntoElement {
    FadeIn { id, generation, content }
}

#[derive(IntoElement)]
struct Reveal {
    id: ElementId,
    open: bool,
    height: f32,
    content: AnyElement,
}

#[derive(IntoElement)]
struct Chevron {
    id: ElementId,
    open: bool,
    content: Svg,
}

#[derive(IntoElement)]
struct FadeIn {
    id: ElementId,
    generation: u64,
    content: AnyElement,
}

struct FadeState {
    generation: u64,
    started: Instant,
}

impl FadeState {
    fn sync(&mut self, generation: u64, now: Instant) {
        if self.generation != generation {
            self.generation = generation;
            self.started = now;
        }
    }

    fn sample(&self, now: Instant, animate: bool) -> (f32, bool) {
        if !animate {
            return (1., false);
        }
        let span = crate::motion_policy::diagnostic_span(
            std::time::Duration::from_millis(crate::motion::TRANSIENT_MS),
        );
        let elapsed = now.saturating_duration_since(self.started);
        if elapsed >= span {
            return (1., false);
        }
        let t = crate::motion_policy::ease_out(elapsed, span);
        (0.55 + 0.45 * t, true)
    }
}

#[derive(Default)]
struct Motion {
    initialized: bool,
    spring: crate::motion_policy::Spring,
}

impl Motion {
    fn sample(&mut self, open: bool, now: Instant, animate: bool) -> (f32, bool) {
        let target = if open { 1. } else { 0. };
        if !self.initialized {
            self.initialized = true;
            return self.spring.sample(target, true, now, DURATION_MS);
        }
        let (amount,active) = self.spring.sample(target, !animate, now, DURATION_MS);
        (amount.clamp(0.,1.),active)
    }
}

/// Animate the absolute visible height, not a fraction of the latest content
/// height. A drive-space result or reordered section can arrive mid-disclosure.
#[derive(Default)]
struct HeightMotion {
    initialized: bool,
    tween: crate::motion_policy::Tween,
}
impl HeightMotion {
    fn sample(&mut self, open: bool, height: f32, now: Instant, animate: bool) -> (f32, bool) {
        let target = if open { height.max(0.) } else { 0. };
        let instant = !self.initialized || !animate;
        self.initialized = true;
        let (value, active) = self.tween.sample(target, instant, now, DURATION_MS);
        (value.max(0.), active)
    }
}

impl RenderOnce for Reveal {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = window.use_keyed_state(self.id.clone(), cx, |_, _| HeightMotion::default());
        let now = Instant::now();
        let (visible_height, active) = state.update(cx, |motion, _| {
            motion.sample(self.open, self.height, now, crate::theme::animations())
        });
        if active {
            window.request_animation_frame();
        }
        let fully_closed = visible_height <= 0. && !self.open;
        div()
            .id(self.id)
            .relative()
            .h(px(visible_height))
            .w_full()
            .flex_none()
            .min_h_0()
            .overflow_hidden()
            .when(!fully_closed, |element| element.child(div().h(px(self.height)).w_full().flex_none().child(self.content)))
            // Closing rows are visible only for continuity. No invisible
            // actionable entries may remain after the group has settled.
            .when(!self.open && !fully_closed, |element| element.child(crate::popup_motion::shield()))
    }
}

impl RenderOnce for Chevron {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = window.use_keyed_state(self.id.clone(), cx, |_, _| Motion::default());
        let now = Instant::now();
        let (amount, active) = state.update(cx, |motion, _| {
            motion.sample(self.open, now, crate::theme::animations())
        });
        if active {
            window.request_animation_frame();
        }
        self.content.with_transformation(gpui::Transformation::rotate(gpui::radians(
            amount * std::f32::consts::FRAC_PI_2,
        )))
    }
}

impl RenderOnce for FadeIn {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let generation = self.generation;
        let now = Instant::now();
        let state = window.use_keyed_state(self.id, cx, |_, _| FadeState { generation, started: now });
        let (alpha, active) = state.update(cx, |fade, _| {
            fade.sync(generation, now);
            fade.sample(now, crate::theme::animations())
        });
        if active {
            window.request_animation_frame();
        }
        div().flex_none().opacity(alpha).child(self.content)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn first_sample_settles_to_requested_state_without_startup_motion() {
        let now = Instant::now();
        let mut motion = Motion::default();
        assert_eq!(motion.sample(true, now, true), (1., false));
        assert_eq!(motion.sample(true, now + Duration::from_millis(40), true), (1., false));
    }

    #[test]
    fn later_toggle_animates_and_reversal_starts_at_current_value() {
        let now = Instant::now();
        let mut motion = Motion::default();
        motion.sample(false, now, true);
        assert_eq!(motion.sample(true, now, true), (0., true));
        let midway = now + Duration::from_millis(80);
        let (before, active) = motion.sample(true, midway, true);
        assert!(active && before > 0. && before < 1.);
        let (reversed, active) = motion.sample(false, midway, true);
        assert_eq!(reversed, before);
        assert!(active);
    }

    #[test]
    fn content_resize_during_opening_preserves_visible_height() {
        let now = Instant::now();
        let mut motion = HeightMotion::default();
        assert_eq!(motion.sample(false, 100., now, true), (0., false));
        motion.sample(true, 100., now, true);
        let middle = now + Duration::from_millis(80);
        let before = motion.sample(true, 100., middle, true).0;
        assert_eq!(motion.sample(true, 200., middle, true).0, before);
        assert_eq!(motion.sample(true, 200., middle + Duration::from_millis(200), true), (200., false));
        assert_eq!(motion.sample(false, 50., middle + Duration::from_millis(200), true).0, 200.);
        assert_eq!(motion.sample(false, 50., middle + Duration::from_millis(200), false), (0., false));
    }

    #[test]
    fn disabling_animation_finishes_immediately() {
        let now = Instant::now();
        let mut motion = Motion::default();
        motion.sample(false, now, true);
        motion.sample(true, now, true);
        assert_eq!(motion.sample(false, now + Duration::from_millis(25), false), (0., false));
    }

    #[test]
    fn fade_in_replays_when_generation_advances_and_skips_when_disabled() {
        let start = Instant::now();
        let mut fade = FadeState { generation: 1, started: start };
        let (initial, active) = fade.sample(start, true);
        assert!((initial - 0.55).abs() < 0.001 && active);
        let settled = start + Duration::from_millis(crate::motion::TRANSIENT_MS);
        assert_eq!(fade.sample(settled, true), (1., false));
        fade.sync(2, settled);
        let (replayed, active) = fade.sample(settled, true);
        assert!((replayed - 0.55).abs() < 0.001 && active);
        let (mid, active) = fade.sample(settled + Duration::from_millis(crate::motion::TRANSIENT_MS / 2), true);
        assert!(active && mid > replayed && mid < 1.);
        assert_eq!(fade.sample(settled, false), (1., false));
    }
}
