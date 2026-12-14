//! Shared timing and interpolation, independent of GPUI and file state.
use std::time::{Duration, Instant};

// Shared motion policy. Preserve the current visual timing while consolidating curves.
pub(crate) const ITEM_REFLOW: Duration = Duration::from_millis(180);
pub(crate) const TRANSIENT_MS: u64 = 120;
pub(crate) const DISCLOSURE_MS: u64 = 160;
pub(crate) const HOVER: Duration = Duration::from_millis(100);
/// Bounded entry accent; its entire tail fits inside the 140 ms list entrance.
pub(crate) const ENTRY_STAGGER_LIMIT: usize = 8;
pub(crate) fn entry_appearance(elapsed: Duration, index: usize) -> (f32,f32) {
    if index >= ENTRY_STAGGER_LIMIT {return (1.,0.);}
    let delay = diagnostic_span(Duration::from_millis(index as u64 * 4));
    let t = ease_out(elapsed.saturating_sub(delay),diagnostic_span(Duration::from_millis(95)));
    (0.65 + 0.35*t, 5.*(1.-t))
}

/// Optional, process-local diagnostic slowdown for migrated visual clocks.
/// The factor is fixed at launch, so retargets never change time scale midflight.
pub(crate) fn diagnostic_span(span: Duration) -> Duration {
    #[cfg(test)]
    { span }
    #[cfg(not(test))]
    {
        static SCALE: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
        let factor = *SCALE.get_or_init(|| std::env::var("PAPKA_MOTION_SLOW").ok()
            .and_then(|s| s.parse::<u32>().ok()).filter(|n| [1, 2, 4].contains(n)).unwrap_or(1));
        span * factor
    }
}

pub(crate) fn ease_out_fraction(t: f32) -> f32 { 1. - (1. - t).powi(3) }
pub(crate) fn smoothstep(t: f32) -> f32 { t * t * (3. - 2. * t) }

/// Eased progress of an opening (0 → 1) `elapsed` into `span`.
pub(crate) fn ease_out(elapsed: Duration, span: Duration) -> f32 {
    let t = (elapsed.as_secs_f32() / span.as_secs_f32()).clamp(0., 1.);
    ease_out_fraction(t)
}

pub(crate) const PANE_OPEN_MS: u64 = 220;
pub(crate) const PANE_CLOSE_MS: u64 = 140;
pub(crate) const PREVIEW_FADE: Duration = Duration::from_millis(150);

pub(crate) const ROW_SELECTION: Duration = Duration::from_millis(125);

/// Ease into and out of near-linear travel so speeding up the selection
/// cannot cause a one-frame jump on a 30 Hz display. Peak slope is only 1.25.
pub(crate) fn row_selection_progress(t: f32) -> f32 {
    const RAMP: f32 = 0.2;
    let t = t.clamp(0., 1.);
    if t < RAMP {
        t * t / (2. * RAMP * (1. - RAMP))
    } else if t > 1. - RAMP {
        let left = 1. - t;
        1. - left * left / (2. * RAMP * (1. - RAMP))
    } else {
        (t - RAMP / 2.) / (1. - RAMP)
    }
}

/// Only Papka-Test may compare the two fixed review suggestions. Production
/// and untraced test builds always use the shipping clocks. Keep this separate
/// from diagnostic_span: other 100/220 ms timers must not be affected.
pub(crate) fn review_clocks() -> (Duration, u64) {
    const NORMAL: (Duration, u64) = (HOVER, PANE_OPEN_MS);
    if cfg!(test) || option_env!("PAPKA_TEST_BUILD").is_none() {
        return NORMAL;
    }
    static CLOCKS: std::sync::OnceLock<(Duration, u64)> = std::sync::OnceLock::new();
    *CLOCKS.get_or_init(|| {
        if std::env::var("PAPKA_UI_TRACE").as_deref() == Ok("1")
            && std::env::var("PAPKA_MOTION_TRIAL").as_deref() == Ok("80-190")
        {
            (Duration::from_millis(80), 190)
        } else {
            NORMAL
        }
    })
}

#[derive(Default)]
pub(crate) struct Tween { from:f32, target:f32, started:Option<Instant> }
impl Tween {
    pub fn sample(&mut self,target:f32,instant:bool,now:Instant,ms:u64)->(f32,bool) {
        if ms == 0 { self.from=target;self.target=target;self.started=None;return(target,false); }
        let span=diagnostic_span(Duration::from_millis(ms));
        let value=match self.started {
            Some(at)=>{let t=(now.saturating_duration_since(at).as_secs_f32()/span.as_secs_f32()).clamp(0.,1.);self.from+(self.target-self.from)*ease_out_fraction(t)},
            None=>self.target,
        };
        if instant {self.from=target;self.target=target;self.started=None;return(target,false);}
        if (target-self.target).abs()>0.01 {self.from=value;self.target=target;self.started=Some(now);}
        let active=self.started.is_some_and(|at|now.saturating_duration_since(at)<span);
        if !active {self.started=None;return(self.target,false);}
        (value,true)
    }
}

/// Critically damped scalar motion. Unlike a restartable easing, a
/// retarget preserves velocity as well as position. The analytic solution
/// is independent of render frequency; a bounded tail stops frame requests.
#[derive(Default)]
pub(crate) struct Spring {
    from: f32,
    velocity: f32,
    target: f32,
    started: Option<Instant>,
}

impl Spring {
    fn pose(&self, now: Instant, span: Duration) -> (f32, f32) {
        let Some(start) = self.started else { return (self.target, 0.); };
        let elapsed = now.saturating_duration_since(start);
        if elapsed.is_zero() { return (self.from, self.velocity); }
        if elapsed >= span * 2 { return (self.target, 0.); }
        let t = elapsed.as_secs_f32();
        let omega = 8. / span.as_secs_f32();
        let distance = self.from - self.target;
        let c = self.velocity + omega * distance;
        let decay = (-omega * t).exp();
        (self.target + (distance + c * t) * decay, (self.velocity - omega * c * t) * decay)
    }

    /// Panel geometry may not cross the workspace's physical bounds, even
    /// if a velocity-preserving reversal would overshoot a boundary.
    pub(crate) fn bounded(&mut self,target:f32,max:f32,instant:bool,now:Instant,ms:u64)->(f32,bool) {
        let max=max.max(0.);
        let target=target.clamp(0.,max);
        let (value,active)=self.sample(target,instant,now,ms);
        let clamped=value.clamp(0.,max);
        if value!=clamped {
            self.sample(clamped,true,now,ms);
            return (clamped,(target-clamped).abs()>0.02);
        }
        (value,active)
    }

    pub(crate) fn sample(&mut self, target: f32, instant: bool, now: Instant, ms: u64) -> (f32, bool) {
        if instant || ms == 0 {
            self.from = target; self.target = target; self.velocity = 0.; self.started = None;
            return (target, false);
        }
        let span = diagnostic_span(Duration::from_millis(ms));
        let (position, velocity) = self.pose(now, span);
        if (target - self.target).abs() > 0.01 {
            self.from = position; self.velocity = velocity; self.target = target; self.started = Some(now);
        }
        if (position - self.target).abs() <= 0.02 && velocity.abs() <= 0.5 {
            self.from = self.target; self.velocity = 0.; self.started = None;
            (self.target, false)
        } else {
            (position, true)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn row_selection_is_faster_without_a_large_frame_step() {
        let at = |ms: f32| row_selection_progress(ms / ROW_SELECTION.as_secs_f32() / 1000.);
        assert_eq!(at(0.), 0.);
        assert_eq!(at(125.), 1.);
        assert!(at(100.) >= 0.875);
        // Different event-to-frame phases at 30, 60 and 144 Hz.
        for hz in [30., 60., 144.] {
            let dt = 1000. / hz;
            for phase in 0..32 {
                let mut last = 0.;
                let mut ms = phase as f32 * dt / 32.;
                while ms < 125. + dt {
                    let next = at(ms);
                    assert!((0. ..=0.34).contains(&(next - last)));
                    last = next;
                    ms += dt;
                }
                assert_eq!(last, 1.);
            }
        }
    }

    #[test]
    fn spring_retargets_with_continuous_position_and_velocity() {
        let now = Instant::now();
        let span = Duration::from_millis(TRANSIENT_MS);
        let mut spring = Spring::default();
        assert_eq!(spring.sample(100., false, now, TRANSIENT_MS), (0., true));
        let mid = now + span / 4;
        let before = spring.pose(mid, span);
        assert!(before.0 > 0. && before.0 < 100.);
        assert!(before.1 > 0.);
        assert_eq!(spring.sample(-20., false, mid, TRANSIENT_MS), (before.0, true));
        let after = spring.pose(mid, span);
        assert!((before.0 - after.0).abs() < 0.001);
        assert!((before.1 - after.1).abs() < 0.001);
        assert_eq!(spring.sample(-20., false, mid + span * 2, TRANSIENT_MS), (-20., false));
        assert_eq!(spring.sample(0., true, mid, TRANSIENT_MS), (0., false));
    }

    #[test]
    fn bounded_panel_spring_respects_a_shrinking_workspace_and_settles() {
        let now=Instant::now();let mut s=Spring::default();
        assert_eq!(s.bounded(300.,300.,true,now,160),(300.,false));
        let (width,active)=s.bounded(0.,120.,false,now,160);
        assert_eq!(width,120.);assert!(active);
        assert_eq!(s.bounded(0.,120.,false,now,160),(120.,true));
        let (width,_)=s.bounded(0.,120.,false,now+Duration::from_millis(80),160);
        assert!((0. ..=120.).contains(&width));
        assert_eq!(s.bounded(0.,120.,false,now+Duration::from_millis(400),160),(0.,false));
        assert_eq!(s.bounded(500.,100.,true,now,160),(100.,false));
    }

    #[test]
    fn spring_has_the_same_pose_regardless_of_intermediate_frame_count() {
        let now = Instant::now();
        let mut a = Spring::default();
        let mut b = Spring::default();
        a.sample(50., false, now, TRANSIENT_MS);
        b.sample(50., false, now, TRANSIENT_MS);
        for i in 1..5 { a.sample(50., false, now + Duration::from_millis(i * 10), TRANSIENT_MS); }
        let end = now + Duration::from_millis(50);
        assert_eq!(a.sample(50., false, end, TRANSIENT_MS), b.sample(50., false, end, TRANSIENT_MS));
    }


    #[test]
    fn item_entrance_is_bounded_and_finishes_before_pane_entrance() {
        let first = entry_appearance(Duration::from_millis(12),0);
        let later = entry_appearance(Duration::from_millis(12),7);
        assert!(first.0 > later.0 && first.1 < later.1);
        assert_eq!(entry_appearance(Duration::ZERO,8),(1.,0.));
        for i in 0..ENTRY_STAGGER_LIMIT {
            assert_eq!(entry_appearance(Duration::from_millis(140),i),(1.,0.));
        }
    }

    #[test]
    fn curves_have_exact_endpoints_and_are_monotone() {
        for curve in [ease_out_fraction as fn(f32) -> f32, smoothstep] {
            assert_eq!(curve(0.), 0.);
            assert_eq!(curve(1.), 1.);
            let mut previous = 0.;
            for i in 1..=100 {
                let value = curve(i as f32 / 100.);
                assert!(value >= previous && value <= 1.);
                previous = value;
            }
        }
    }

    #[test]
    fn a_retarget_continues_from_the_current_sample() {
        let start = Instant::now();
        let mut tween = Tween::default();
        assert_eq!(tween.sample(1., false, start, TRANSIENT_MS), (0., true));
        let mid = start + Duration::from_millis(60);
        let before = tween.sample(1., false, mid, TRANSIENT_MS).0;
        assert_eq!(tween.sample(0., false, mid, TRANSIENT_MS), (before, true));
        let end = mid + Duration::from_millis(TRANSIENT_MS);
        assert_eq!(tween.sample(0., false, end, TRANSIENT_MS), (0., false));
    }

    #[test]
    fn unchanged_target_does_not_restart_and_reduced_motion_settles() {
        let start = Instant::now();
        let mut tween = Tween::default();
        tween.sample(1., false, start, TRANSIENT_MS);
        let mid = start + Duration::from_millis(60);
        assert!(tween.sample(1., false, mid, TRANSIENT_MS).1);
        let end = start + Duration::from_millis(TRANSIENT_MS);
        assert_eq!(tween.sample(1., false, end, TRANSIENT_MS), (1., false));
        assert_eq!(tween.sample(0., true, end, TRANSIENT_MS), (0., false));
        assert_eq!(tween.sample(0., false, end, TRANSIENT_MS), (0., false));
    }
}
