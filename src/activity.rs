//! What the island shows besides the music: a timer that survives sleep and restarts, and short alerts that
//! wait for their turn. No Windows call here (except the timer's file), so the rules can be tested.
use crate::image::Rgb;
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::time::{Duration, Instant};

// The system colours of iOS on black
pub const ORANGE: Rgb = [1.0, 0.624, 0.039];
pub const GREEN: Rgb = [0.188, 0.820, 0.345];
pub const RED: Rgb = [1.0, 0.271, 0.227];
pub const BLUE: Rgb = [0.039, 0.518, 1.0];
pub const GREY: Rgb = [0.557, 0.557, 0.576];
pub const WHITE: Rgb = [1.0, 1.0, 1.0];

// ---------------------------------------------------------------- alerts

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Sym { Headphones, Speaker, Screen, Mic, Camera, Wifi, NoNetwork, Drive, Eject, Download, Bell, Caps, Battery }

/// Settings an alert depends on (config.json, island.events).
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind { Battery, Audio, Privacy, Network, Drives, Downloads, Caps, Notifications }

#[derive(Clone, PartialEq, Debug)]
pub enum Trail {
    None,
    Text(String),
    Battery { pct: u8, charging: bool },
    /// Battery of an accessory, as a ring
    Ring(u8),
}

/// What a click on the alert opens.
#[derive(Clone, PartialEq, Debug)]
pub enum Target { Folder(PathBuf), Reveal(PathBuf), Uri(&'static str) }

#[derive(Clone, PartialEq, Debug)]
pub struct Alert {
    pub kind: Kind,
    /// Alerts with the same key replace each other instead of queueing.
    pub key: &'static str,
    pub sym: Sym,
    pub tint: Rgb,
    pub title: String,
    /// Second line (empty: a one-line alert)
    pub sub: String,
    pub trail: Trail,
    pub secs: f32,
    pub open: Option<Target>,
    /// Shown even over a full-screen app
    pub urgent: bool,
    /// Only completes an alert still on screen or waiting; never shows by itself.
    pub update: bool,
}

impl Alert {
    pub fn new(kind: Kind, key: &'static str, sym: Sym, tint: Rgb, title: impl Into<String>) -> Alert {
        Alert { kind, key, sym, tint, title: title.into(), sub: String::new(), trail: Trail::None, secs: 2.6, open: None, urgent: false, update: false }
    }
    pub fn sub(mut self, s: impl Into<String>) -> Alert { self.sub = s.into(); self }
    pub fn trail(mut self, t: Trail) -> Alert { self.trail = t; self }
    pub fn secs(mut self, s: f32) -> Alert { self.secs = s; self }
    pub fn open(mut self, t: Target) -> Alert { self.open = Some(t); self }
    pub fn urgent(mut self, u: bool) -> Alert { self.urgent = u; self }
}

#[derive(Clone, PartialEq, Debug)]
pub enum What { Track, Volume, Event(Alert), Done }

impl What {
    fn key(&self) -> &'static str { match self { What::Track => "track", What::Volume => "volume", What::Event(a) => a.key, What::Done => "done" } }
    /// The end of the timer first, then what the user is doing right now, then the rest in order.
    fn prio(&self) -> u8 { match self { What::Done => 3, What::Volume => 2, What::Event(a) if a.kind == Kind::Caps => 2, _ => 1 } }
    fn urgent(&self) -> bool { match self { What::Done => true, What::Event(a) => a.urgent, _ => false } }
    fn secs(&self) -> f32 { match self { What::Track => 3.0, What::Volume => 1.5, What::Event(a) => a.secs, What::Done => 60.0 } }
}

pub struct Showing { pub what: What, pub since: Instant, until: Instant }

/// The alert on screen and those waiting.
#[derive(Default)]
pub struct Queue { pub cur: Option<Showing>, wait: VecDeque<(What, Instant)> }

const MAX_WAITING: usize = 4;
/// An alert that waited longer than this is no longer news.
const STALE: Duration = Duration::from_secs(10);

impl Queue {
    pub fn show(&mut self, what: What, now: Instant) {
        self.cur = Some(Showing { until: now + Duration::from_secs_f32(what.secs()), what, since: now });
    }

    /// Shown because the mouse is on it: it leaves soon after the mouse does.
    pub fn show_held(&mut self, what: What, now: Instant) {
        self.show(what, now);
        if let Some(c) = &mut self.cur { c.until = now + Duration::from_millis(700); }
    }

    /// `open`: a page is open, only the end of the timer may interrupt it.
    pub fn push(&mut self, what: What, now: Instant, open: bool) {
        let update = matches!(&what, What::Event(a) if a.update);
        if let Some(c) = &mut self.cur {
            if c.what.key() == what.key() {
                let d = if update { c.until.max(now + Duration::from_millis(1300)) } else { now + Duration::from_secs_f32(what.secs()) };
                c.until = d;
                c.what = what;
                return;
            }
        }
        if let Some(w) = self.wait.iter_mut().find(|w| w.0.key() == what.key()) { *w = (what, w.1.max(now)); return; }
        if update { return; }
        if open && what != What::Done {
            // the open player already shows the track and the volume
            if matches!(what, What::Event(_)) { self.enqueue(what, now); }
            return;
        }
        match self.cur.take() {
            Some(c) if what.prio() <= c.what.prio() => { self.cur = Some(c); self.enqueue(what, now); }
            old => {
                // an alert cut almost as soon as it appeared comes back afterwards
                if let Some(c) = old {
                    if now.duration_since(c.since) < Duration::from_secs(1) && matches!(c.what, What::Event(_)) { self.wait.push_front((c.what, now)); }
                }
                self.show(what, now);
            }
        }
    }

    fn enqueue(&mut self, what: What, now: Instant) {
        if self.wait.len() >= MAX_WAITING { self.wait.pop_front(); }
        self.wait.push_back((what, now));
    }

    /// `held`: the mouse is on the alert, it stays.
    pub fn tick(&mut self, now: Instant, open: bool, held: bool) {
        if let Some(c) = &mut self.cur {
            if held { c.until = c.until.max(now + Duration::from_millis(700)); }
            let mut end = c.until;
            // others are waiting: shorter turns
            if !self.wait.is_empty() && c.what != What::Done { end = end.min(c.since + Duration::from_millis(1800)); }
            if now >= end && !held { self.cur = None; }
        }
        if self.cur.is_none() && !open {
            while let Some((w, t)) = self.wait.pop_front() {
                if now.duration_since(t) <= STALE { self.show(w, now); break; }
            }
        }
    }

    /// Full-screen app: only the end of the timer and a battery about to die are kept.
    pub fn only_urgent(&mut self) {
        self.wait.retain(|w| w.0.urgent());
        if !self.urgent() { self.cur = None; }
    }

    pub fn urgent(&self) -> bool { self.cur.as_ref().map_or(false, |c| c.what.urgent()) }

    pub fn done(&self) -> bool { self.cur.as_ref().map_or(false, |c| c.what == What::Done) }
}

// ---------------------------------------------------------------- battery

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Power { pub pct: u8, pub ac: bool, pub charging: bool }

/// Turns the battery readings into alerts, without repeating itself.
#[derive(Default)]
pub struct BatteryRule {
    ac: Option<bool>,
    /// Plugged or unplugged since then, not announced yet
    change: Option<Instant>,
    /// Lowest threshold announced since the last charge
    low: u8,
    full: bool,
}

impl BatteryRule {
    pub fn update(&mut self, p: Power, now: Instant) -> Option<Alert> {
        let level = |p: Power| Trail::Battery { pct: p.pct, charging: p.charging };
        let alert = |tint, title: &str| Alert::new(Kind::Battery, "battery", Sym::Battery, tint, title).trail(level(p)).open(Target::Uri("ms-settings:powersleep"));
        let Some(ac) = self.ac else {
            // first reading: this is the normal state, nothing to say
            *self = BatteryRule { ac: Some(p.ac), change: None, low: [5, 10, 20].into_iter().find(|t| p.pct <= *t).unwrap_or(100), full: p.pct >= 95 };
            return None;
        };
        if ac != p.ac {
            self.ac = Some(p.ac);
            // back to the announced state within the delay: a bad contact, say nothing
            self.change = if self.change.is_some() { None } else { Some(now) };
        }
        if let Some(t) = self.change {
            let waited = now.duration_since(t);
            if p.ac {
                // "charging" may take a moment to come; some laptops stop at 80 %: then it is only plugged in
                if p.charging || waited >= Duration::from_millis(1500) {
                    self.change = None;
                    self.low = 100;
                    self.full = p.pct >= 95;
                    return Some(alert(GREEN, if p.charging { "En charge" } else if p.pct >= 95 { "Batterie chargée" } else { "Branché" }));
                }
            } else if waited >= Duration::from_millis(1000) {
                self.change = None;
                return Some(alert(WHITE, "Sur batterie"));
            }
            return None;
        }
        if p.ac {
            if p.pct >= 100 && !self.full { self.full = true; return Some(alert(GREEN, "Batterie chargée")); }
        } else if let Some(t) = [5, 10, 20].into_iter().find(|t| p.pct <= *t) {
            if t < self.low {
                self.low = t;
                return Some(alert(RED, "Batterie faible").secs(if t <= 10 { 6.0 } else { 4.0 }).urgent(t <= 10).open(Target::Uri("ms-settings:batterysaver")));
            }
        }
        None
    }
}

// ---------------------------------------------------------------- timer

/// Unix time in seconds: unlike a monotonic clock it goes on while the PC sleeps or WallMusic restarts.
pub fn unix() -> f64 { std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64()) }

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub struct Timer {
    pub total: f64,
    end: f64,
    /// Seconds left when it was paused
    paused: Option<f64>,
    /// When it rang, until the user dismisses it
    pub done: Option<f64>,
}

impl Timer {
    pub fn start(secs: f64, now: f64) -> Timer { Timer { total: secs, end: now + secs, paused: None, done: None } }
    pub fn left(&self, now: f64) -> f64 { self.paused.unwrap_or(self.end - now).clamp(0.0, self.total) }
    pub fn is_paused(&self) -> bool { self.paused.is_some() }
    pub fn toggle(&mut self, now: f64) {
        match self.paused.take() { Some(l) => self.end = now + l, None => self.paused = Some(self.left(now)) }
    }
    /// True once, when it reaches zero.
    pub fn ring(&mut self, now: f64) -> bool {
        if self.done.is_some() || self.paused.is_some() || now < self.end { return false; }
        self.done = Some(self.end);
        true
    }
    /// 5:00 at the start and 0:01 in the last second, like the iPhone.
    pub fn text(&self, now: f64) -> String {
        let s = self.left(now).ceil() as u64;
        if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) } else { format!("{}:{:02}", s / 60, s % 60) }
    }
    /// What remains of a saved timer: running, just missed, or too old to matter.
    fn restore(self, now: f64) -> Option<Timer> {
        if !(self.total > 0.0 && self.end.is_finite()) { return None; }
        let since = now - self.done.unwrap_or(self.end);
        if self.paused.is_none() && since > 3600.0 { return None; }
        // the clock was set back: never more than its own duration
        Some(Timer { end: self.end.min(now + self.total), ..self })
    }
}

fn timer_path() -> PathBuf { crate::config::exe_dir().join("timer.json") }

pub fn load_timer() -> Option<Timer> {
    let t: Timer = serde_json::from_str(&std::fs::read_to_string(timer_path()).ok()?).ok()?;
    t.restore(unix())
}

pub fn save_timer(t: Option<&Timer>) {
    match t {
        Some(t) => if let Ok(s) = serde_json::to_string(t) { let _ = std::fs::write(timer_path(), s); },
        None => { let _ = std::fs::remove_file(timer_path()); }
    }
}

/// "30 s", "5 min", "1 h", "1 h 30"
pub fn duration_label(secs: f64) -> String {
    if secs < 59.5 { return format!("{} s", secs.round() as u64); }
    let m = (secs / 60.0).round() as u64;
    match (m / 60, m % 60) { (0, m) => format!("{m} min"), (h, 0) => format!("{h} h"), (h, m) => format!("{h} h {m:02}") }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev(key: &'static str) -> What { What::Event(Alert::new(Kind::Network, key, Sym::Wifi, WHITE, key)) }
    fn cur(q: &Queue) -> &'static str { q.cur.as_ref().map_or("-", |c| c.what.key()) }
    const S: Duration = Duration::from_secs(1);

    #[test]
    fn alerts_take_turns() {
        let t = Instant::now();
        let mut q = Queue::default();
        q.push(ev("a"), t, false);
        q.push(ev("b"), t, false);
        q.push(What::Track, t, false);
        assert_eq!(cur(&q), "a");
        q.tick(t + S * 2, false, false); // shortened: others wait
        assert_eq!(cur(&q), "b");
        q.tick(t + S * 4, false, false);
        assert_eq!(cur(&q), "track");
        q.tick(t + S * 8, false, false);
        assert_eq!(cur(&q), "-");
    }

    #[test]
    fn volume_cuts_in_and_the_alert_comes_back() {
        let t = Instant::now();
        let mut q = Queue::default();
        q.push(ev("a"), t, false);
        q.push(What::Volume, t + S / 2, false);
        assert_eq!(cur(&q), "volume");
        q.tick(t + S * 3, false, false);
        assert_eq!(cur(&q), "a");
        q.push(What::Done, t + S * 3, false);
        q.push(What::Volume, t + S * 4, false);
        assert_eq!(cur(&q), "done"); // nothing covers the end of the timer
    }

    #[test]
    fn open_page_keeps_events_for_later_and_drops_old_ones() {
        let t = Instant::now();
        let mut q = Queue::default();
        q.push(What::Volume, t, true);
        q.push(ev("a"), t, true);
        q.tick(t + S, true, false);
        assert_eq!(cur(&q), "-");
        q.tick(t + S * 2, false, false);
        assert_eq!(cur(&q), "a");
        q.cur = None;
        q.push(ev("b"), t, true);
        q.tick(t + S * 30, false, false);
        assert_eq!(cur(&q), "-");
    }

    #[test]
    fn full_screen_keeps_only_what_matters() {
        let t = Instant::now();
        let mut q = Queue::default();
        q.push(ev("a"), t, false);
        q.push(What::Track, t, false);
        q.only_urgent();
        q.tick(t, false, false);
        assert_eq!(cur(&q), "-");
        q.push(What::Event(Alert::new(Kind::Battery, "battery", Sym::Battery, RED, "Batterie faible").urgent(true)), t, false);
        q.push(ev("a"), t, false);
        q.only_urgent();
        q.tick(t + S, false, false);
        assert_eq!(cur(&q), "battery");
        q.tick(t + S * 9, false, false);
        assert_eq!(cur(&q), "-");
    }

    #[test]
    fn same_subject_is_replaced_and_updates_never_pop() {
        let t = Instant::now();
        let mut q = Queue::default();
        let mut u = Alert::new(Kind::Audio, "audio", Sym::Headphones, WHITE, "Casque").trail(Trail::Ring(50));
        u.update = true;
        q.push(What::Event(u.clone()), t, false);
        assert_eq!(cur(&q), "-");
        q.push(What::Event(Alert::new(Kind::Audio, "audio", Sym::Headphones, WHITE, "Casque")), t, false);
        q.push(What::Event(u.clone()), t + S, false);
        assert!(matches!(&q.cur.as_ref().unwrap().what, What::Event(a) if a.trail == Trail::Ring(50)));
        // the mouse holds it
        q.tick(t + S * 9, false, true);
        assert_eq!(cur(&q), "audio");
        q.tick(t + S * 12, false, false);
        assert_eq!(cur(&q), "-");
    }

    fn titles(steps: &[(u64, u8, bool, bool)]) -> Vec<String> {
        let t = Instant::now();
        let mut r = BatteryRule::default();
        steps.iter().filter_map(|&(ms, pct, ac, charging)| r.update(Power { pct, ac, charging }, t + Duration::from_millis(ms))).map(|a| a.title).collect()
    }

    #[test]
    fn battery_says_things_once() {
        // plugged in, the charge starts a moment later; then full
        assert_eq!(titles(&[(0, 60, false, false), (100, 60, true, false), (900, 60, true, true), (2000, 61, true, true), (9000, 100, true, false), (9500, 100, true, false)]),
                   ["En charge", "Batterie chargée"]);
        // bad contact
        assert!(titles(&[(0, 60, true, true), (100, 60, false, false), (400, 60, true, true), (5000, 60, true, true)]).is_empty());
        // charge limited to 80 %
        assert_eq!(titles(&[(0, 80, false, false), (100, 80, true, false), (1000, 80, true, false), (1700, 80, true, false)]), ["Branché"]);
        // thresholds, no repeat when the level wobbles
        assert_eq!(titles(&[(0, 22, false, false), (1, 20, false, false), (2, 21, false, false), (3, 20, false, false), (4, 10, false, false), (5, 9, false, false), (6, 4, false, false)]),
                   ["Batterie faible"; 3]);
        // started when already low: no alert
        assert!(titles(&[(0, 8, false, false), (1, 7, false, false)]).is_empty());
    }

    #[test]
    fn timer_counts_and_survives() {
        let mut t = Timer::start(300.0, 1000.0);
        assert_eq!((t.text(1000.0), t.text(1000.5), t.text(1299.5)), ("5:00".into(), "5:00".into(), "0:01".into()));
        t.toggle(1100.0);
        assert_eq!(t.left(5000.0), 200.0);
        assert!(!t.ring(5000.0)); // paused
        t.toggle(5000.0);
        assert!(!t.ring(5199.0) && t.ring(5200.5) && !t.ring(5201.0));
        assert_eq!(Timer::start(5400.0, 0.0).text(0.0), "1:30:00");
        // restart: still running, missed a little, missed yesterday, clock set back
        let s = Timer::start(300.0, 1000.0);
        assert_eq!(s.clone().restore(1100.0).unwrap().left(1100.0), 200.0);
        assert!(s.clone().restore(1400.0).unwrap().ring(1400.0));
        assert!(s.clone().restore(90000.0).is_none());
        assert_eq!(s.restore(0.0).unwrap().left(0.0), 300.0);
        assert_eq!((duration_label(300.0), duration_label(5400.0), duration_label(3600.0)), ("5 min".into(), "1 h 30".into(), "1 h".into()));
    }
}
