//! What ties the wallpaper to the island: the picture gives way around it, waves leave it when it moves, and
//! what it announces colours the whole screen for a moment. This is only the state and its timing; the picture
//! is bent and lit in the shaders (bend, finish and ps_blend in effects.hlsl).
use crate::activity::{Alert, Kind, Trail, GREEN, ORANGE, RED, WHITE};
use crate::draw::{ease, lerp3, sm};
use crate::image::Rgb;
use windows::Win32::Foundation::RECT;

/// The island's shape now, in screen pixels.
#[derive(Clone, Copy, Default, Debug)]
pub struct Body {
    pub cx: f32,
    pub half: f32,
    pub h: f32,
    pub r: f32,
    /// Screen edge it hangs from
    pub edge: f32,
    pub bottom: bool,
    /// Pixels per logical unit
    pub scale: f32,
}

/// Something that just happened in the island.
#[derive(Clone, Debug)]
pub enum Moment {
    /// It changes size: height gained or lost, logical px
    Shape(f32),
    /// A drop splits off, at this x (screen px)
    Drop(f32),
    Alert(Alert),
}

const WAVES: usize = 6;
/// Logical px per second (also in effects.hlsl)
const SPEED: f32 = 950.0;
const WAVE_LIFE: f32 = 2.6;
const TIDE_LIFE: f32 = 3.8;
/// Without Internet the colours come back by themselves after a while (s).
const OFFLINE_MAX: f32 = 20.0;

struct Wave { x: f32, half: f32, age: f32, amp: f32, col: Rgb, light: f32 }

/// Constants of the shaders, in their order (register b0, after the waveform).
#[repr(C)]
#[derive(Clone, Copy, Default, Debug)]
pub struct Uniforms {
    /// Centre x, half width, height, corner radius (logical px of this screen)
    island: [f32; 4],
    /// Screen size (logical px), island at the bottom, anything to draw
    link: [f32; 4],
    /// Centre x, half width of the source, age, amplitude
    waves: [[f32; 4]; WAVES],
    /// Crest colour, strength of its light
    tints: [[f32; 4]; WAVES],
    /// Colour, level (0..1)
    tide: [f32; 4],
    /// Opacity of the tide, phase of the ripples, strength of the push
    tide2: [f32; 4],
    edge: [f32; 4],
    /// Colour lost (0..1), radius within which it is back
    drain: [f32; 4],
    /// Transition between tracks: 1 = spreads from the island, radius of the front
    reveal: [f32; 4],
}

#[derive(Default)]
pub struct Link {
    /// 0 = off, 1 = normal
    pub strength: f32,
    waves: Vec<Wave>,
    /// Colour, level, time
    tide: Option<(Rgb, f32, f32)>,
    edge: Rgb,
    edge_a: f32,
    /// Low battery: time since the alert
    breath: Option<f32>,
    drain: f32,
    /// Time without Internet
    offline: Option<f32>,
    /// Time since it is back
    back: Option<f32>,
    phase: f32,
    push: f32,
    moving: bool,
}

impl Link {
    pub fn on(&self) -> bool { self.strength > 0.01 }

    /// Something is animated: the wallpaper runs at full speed, even while the music is paused.
    pub fn moving(&self) -> bool { self.on() && self.moving }

    fn wave(&mut self, b: &Body, x: f32, half: f32, amp: f32, col: Rgb, light: f32, delay: f32) {
        if self.waves.len() >= WAVES { self.waves.remove(0); }
        self.waves.push(Wave { x, half: half / b.scale, age: -delay, amp, col, light });
    }

    /// `ring`: the timer is ringing, with the brightness of its blink (0..1). `calm`: light only, no motion.
    pub fn update(&mut self, dt: f32, moments: Vec<Moment>, b: &Body, ring: Option<f32>, calm: bool) {
        if !self.on() { *self = Link { strength: self.strength, ..Default::default() }; return; }
        for m in moments {
            match m {
                Moment::Shape(dh) if calm || dh.abs() < 10.0 => {}
                Moment::Shape(dh) => {
                    // opening pushes the water; closing only lets it settle
                    let k = (dh.abs() / 160.0).min(1.0);
                    let amp = (4.0 + 11.0 * k) * if dh > 0.0 { 1.0 } else { 0.45 };
                    self.wave(b, b.cx, b.half * 0.8, amp, WHITE, 0.24 + 0.26 * k, 0.05);
                }
                Moment::Drop(x) => if !calm { self.wave(b, x, 8.0, 5.0, WHITE, 0.28, 0.10); },
                Moment::Alert(a) => self.alert(&a, b, calm),
            }
        }

        for w in &mut self.waves { w.age += dt; }
        self.waves.retain(|w| w.age < WAVE_LIFE);
        if let Some(t) = &mut self.tide { t.2 += dt; if t.2 > TIDE_LIFE { self.tide = None; } }
        self.phase = (self.phase + dt) % 1000.0;

        // edges: the timer that rings, or two breaths of red
        if let Some(t) = &mut self.breath { *t += dt; if *t > 3.4 { self.breath = None; } }
        let (col, target) = match (ring, self.breath) {
            (Some(p), _) => (ORANGE, 0.30 + 0.70 * p.clamp(0.0, 1.0)),
            (_, Some(t)) => (RED, 0.6 * (std::f32::consts::PI * t / 1.7).sin().powi(2)),
            _ => (self.edge, 0.0),
        };
        if self.edge_a < 0.01 { self.edge = col; } else { self.edge = lerp3(self.edge, col, 1.0 - (-dt / 0.2).exp()); }
        ease(&mut self.edge_a, target, dt, if target > 0.0 { 0.10 } else { 0.35 });
        if target == 0.0 && self.edge_a < 0.004 { self.edge_a = 0.0; }

        // colours
        if let Some(t) = &mut self.offline { *t += dt; if *t > OFFLINE_MAX { self.offline = None; } }
        if let Some(t) = &mut self.back { *t += dt; if *t * SPEED > 6000.0 { self.back = None; self.drain = 0.0; } }
        if self.back.is_none() {
            ease(&mut self.drain, if self.offline.is_some() { 1.0 } else { 0.0 }, dt, if self.offline.is_some() { 0.5 } else { 2.5 });
            if self.offline.is_none() && self.drain < 0.004 { self.drain = 0.0; }
        }

        let push = if calm { 0.0 } else { (b.h / b.scale.max(0.1) - 6.0).max(0.0) };
        let settling = (push - self.push).abs() > 0.05;
        self.push = push;
        self.moving = settling || !self.waves.is_empty() || self.tide.is_some() || self.edge_a > 0.0 || self.back.is_some()
            || (self.drain > 0.0 && self.drain < 0.99);
    }

    fn alert(&mut self, a: &Alert, b: &Body, calm: bool) {
        match (a.kind, &a.trail) {
            (Kind::Battery, Trail::Battery { pct, .. }) if a.tint == GREEN => self.tide = Some((GREEN, *pct as f32 / 100.0, 0.0)),
            (Kind::Battery, _) if a.tint == RED => self.breath = Some(0.0),
            (Kind::Network, _) if a.tint == RED => { self.offline = Some(0.0); self.back = None; }
            (Kind::Network, _) => {
                self.offline = None;
                if self.drain > 0.05 { self.back = Some(0.0); }
            }
            _ => {}
        }
        if calm { return; }
        let (amp, light) = match a.kind {
            Kind::Caps => return,
            Kind::Privacy | Kind::Notifications => (6.0, 0.36),
            Kind::Battery => (7.0, 0.34),
            _ => (11.0, 0.52),
        };
        self.wave(b, b.cx, b.half * 0.8, amp, a.tint, light, 0.05);
        // a headset connects: a second, softer one answers
        if a.kind == Kind::Audio { self.wave(b, b.cx, b.half * 0.8, amp * 0.6, a.tint, light * 0.6, 0.30); }
    }

    /// Constants for one screen (rectangle in screen px). `trans`: its transition, from 1 to 0.
    pub fn frame(&self, s: &RECT, b: &Body, trans: f32) -> Uniforms {
        let mut u = Uniforms::default();
        if !self.on() || b.scale <= 0.0 { return u; }
        let k = 1.0 / b.scale;
        let x = |v: f32| (v - s.left as f32) * k;
        let (w, h) = ((s.right - s.left) as f32 * k, (s.bottom - s.top) as f32 * k);
        // Another screen: the island is out of it, but the waves cross over.
        let here = b.cx >= s.left as f32 && b.cx < s.right as f32 && b.edge >= s.top as f32 - 1.0 && b.edge <= s.bottom as f32 + 1.0;
        let st = self.strength.min(2.0);
        u.island = [x(b.cx), b.half * k, if here { self.push } else { 0.0 }, b.r * k];
        u.link = [w, h, if b.bottom { 1.0 } else { 0.0 }, 0.0];
        let mut any = here && self.push > 0.1;
        for (i, wv) in self.waves.iter().enumerate().filter(|w| w.1.age > 0.0) {
            // born with the movement, not in one frame
            u.waves[i] = [x(wv.x), wv.half, wv.age, wv.amp * st * sm(0.0, 0.12, wv.age)];
            u.tints[i] = [wv.col[0], wv.col[1], wv.col[2], wv.light * st.min(1.5) * sm(0.0, 0.12, wv.age)];
            any = true;
        }
        if let Some((c, level, t)) = self.tide {
            let rise = 1.0 - (1.0 - (t / 1.6).min(1.0)).powi(3);
            u.tide = [c[0], c[1], c[2], level * rise];
            u.tide2[0] = sm(0.0, 0.3, t) * (1.0 - sm(2.3, TIDE_LIFE, t)) * st.min(1.3);
            any = true;
        }
        u.tide2[1] = self.phase;
        u.tide2[2] = st;
        if self.edge_a > 0.0 { u.edge = [self.edge[0], self.edge[1], self.edge[2], self.edge_a * st.min(1.3)]; any = true; }
        if self.drain > 0.0 { u.drain = [self.drain, self.back.map_or(-1000.0, |t| t * SPEED), 0.0, 0.0]; any = true; }
        if trans > 0.0 {
            // from the nearest point of the screen to its farthest corner, whatever its size
            let half = b.half * k;
            let cx = x(b.cx);
            let ey = if b.bottom { h } else { 0.0 };
            let dist = |px: f32, py: f32| ((px - cx).abs() - half).max(0.0).hypot(py - ey);
            let far = [(0.0, 0.0), (w, 0.0), (0.0, h), (w, h)].iter().map(|p| dist(p.0, p.1)).fold(0.0, f32::max);
            let near = dist(cx.clamp(0.0, w), ey);
            u.reveal = [1.0, near - 120.0 + (far + 260.0 - near) * (1.0 - trans), 0.0, 0.0];
        }
        u.link[3] = if any { 1.0 } else { 0.0 };
        u
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::activity::{Sym, BLUE};

    const S: RECT = RECT { left: 0, top: 0, right: 2880, bottom: 1800 };
    fn body(h: f32) -> Body { Body { cx: 1440.0, half: 80.0, h: h * 2.0, r: 20.0, edge: 0.0, bottom: false, scale: 2.0 } }
    fn run(l: &mut Link, secs: f32, b: &Body, ring: Option<f32>) { for _ in 0..(secs * 60.0) as i32 { l.update(1.0 / 60.0, Vec::new(), b, ring, false); } }
    fn alert(kind: Kind, tint: Rgb, trail: Trail) -> Vec<Moment> { vec![Moment::Alert(Alert::new(kind, "x", Sym::Bell, tint, "").trail(trail))] }

    #[test]
    fn everything_calms_down() {
        let mut l = Link { strength: 1.0, ..Default::default() };
        let b = body(5.0);
        l.update(0.016, vec![Moment::Shape(160.0), Moment::Drop(1500.0)], &b, None, false);
        l.update(0.016, alert(Kind::Battery, GREEN, Trail::Battery { pct: 80, charging: true }), &b, None, false);
        run(&mut l, 1.7, &b, Some(1.0));
        let u = l.frame(&S, &b, 0.0);
        assert!(l.moving() && u.link[3] == 1.0 && (u.tide[3] - 0.8).abs() < 0.01 && u.edge[3] > 0.9);
        run(&mut l, 6.0, &b, None);
        assert!(!l.moving());
        assert_eq!(l.frame(&S, &b, 0.0).link[3], 0.0); // nothing left to compute in the shaders
    }

    #[test]
    fn colours_go_and_come_back() {
        let mut l = Link { strength: 1.0, ..Default::default() };
        let b = body(5.0);
        l.update(0.016, alert(Kind::Network, RED, Trail::None), &b, None, false);
        run(&mut l, 5.0, &b, None);
        assert!(l.frame(&S, &b, 0.0).drain[0] > 0.95 && !l.moving());
        l.update(0.016, alert(Kind::Network, BLUE, Trail::None), &b, None, false);
        run(&mut l, 1.0, &b, None);
        let d = l.frame(&S, &b, 0.0).drain;
        assert!(d[0] > 0.9 && d[1] > 800.0);
        run(&mut l, 8.0, &b, None);
        assert_eq!(l.drain, 0.0);
        // a long cut: they return without the network
        l.update(0.016, alert(Kind::Network, RED, Trail::None), &b, None, false);
        run(&mut l, 45.0, &b, None);
        assert_eq!(l.drain, 0.0);
    }

    #[test]
    fn transition_covers_every_screen() {
        let l = Link { strength: 1.0, ..Default::default() };
        let b = body(54.0);
        let right = RECT { left: 2880, top: 0, right: 2880 + 3840, bottom: 2160 };
        for s in [S, right] {
            let (first, last) = (l.frame(&s, &b, 1.0).reveal[1], l.frame(&s, &b, 0.0001).reveal[1]);
            let w = (s.right - s.left) as f32 / 2.0;
            let near = ((s.left as f32 - 1440.0) / 2.0 - 40.0).max(0.0);
            assert!(first <= near && last > near + w / 2.0, "{first} {last}");
        }
        assert_eq!(Link::default().frame(&S, &b, 0.5).reveal[0], 0.0); // off: plain crossfade
        // the island only presses on its own screen
        let mut l = l;
        run(&mut l, 0.1, &b, None);
        assert!(l.frame(&S, &b, 0.0).island[2] > 40.0 && l.frame(&right, &b, 0.0).island[2] == 0.0);
    }

    #[test]
    fn off_means_off() {
        let mut l = Link::default();
        l.update(0.016, vec![Moment::Shape(160.0)], &body(100.0), Some(1.0), false);
        assert!(!l.moving() && l.frame(&S, &body(100.0), 0.5).link[3] == 0.0);
    }
}
