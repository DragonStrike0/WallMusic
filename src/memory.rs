//! Musical memory: every listen of 20 s or more, one JSON line each in memory.jsonl next to the exe.
//! It never leaves the PC. The "world" effect grows from it: one plant per artist.
use crate::audio::AudioState;
use crate::media::Snapshot;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::Write;
use std::time::{Duration, Instant};

/// Seconds played before a listen counts.
const MIN_SECS: f32 = 20.0;
/// A pause longer than this ends the listen.
const PAUSE: Duration = Duration::from_secs(120);

#[derive(Serialize, Deserialize, Clone, Default, Debug, PartialEq)]
#[serde(default)]
pub struct Listen {
    pub title: String,
    pub artist: String,
    pub app: String,
    /// Unix time of the start, seconds.
    pub at: u64,
    /// Seconds really played (0: known from the old history, duration unknown).
    pub secs: u32,
    /// Average sound of the listen (0..1) and tempo (0: unknown).
    pub bass: f32,
    pub mid: f32,
    pub treble: f32,
    pub bpm: f32,
    /// Accent colour of the cover, RGB.
    pub color: [u8; 3],
}

/// What the world knows about an artist.
#[derive(Clone, Debug, PartialEq)]
pub struct Plant {
    pub seed: u32,
    pub secs: f32,
    pub plays: u32,
    pub bass: f32,
    pub mid: f32,
    pub treble: f32,
    pub color: [f32; 3],
    /// Days since the last listen.
    pub idle_days: f32,
}

struct Current {
    l: Listen,
    secs: f32,
    /// Weight of the sound averages (seconds with audio) and of the tempo.
    heard: f32,
    bpm_t: f32,
    last_play: Instant,
}

pub struct Memory {
    pub enabled: bool,
    path: std::path::PathBuf,
    list: Vec<Listen>,
    cur: Option<Current>,
    last: Instant,
}

/// Same artist, whatever the case and the "- Topic" suffix of YouTube.
pub fn artist_key(a: &str) -> String {
    let a = a.trim().to_lowercase();
    a.strip_suffix("- topic").unwrap_or(&a).trim().to_string()
}

fn hash(s: &str) -> u32 { s.bytes().fold(0x811c9dc5u32, |h, b| (h ^ b as u32).wrapping_mul(0x01000193)) }

fn parse(text: &str) -> Vec<Listen> {
    // A line cut by a crash is skipped, the others stay.
    text.lines().filter_map(|l| serde_json::from_str(l).ok()).collect()
}

impl Memory {
    pub fn load(path: std::path::PathBuf, enabled: bool, history: &[crate::history::Entry]) -> Memory {
        let mut m = Memory { enabled, list: Vec::new(), cur: None, last: Instant::now(), path };
        match std::fs::read(&m.path) {
            Ok(b) => m.list = parse(&String::from_utf8_lossy(&b)),
            // First run: the recent tracks already known become the first seedlings.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && enabled => {
                for h in history.iter().rev() {
                    let l = Listen { title: h.title.clone(), artist: h.artist.clone(), app: h.app.clone(), at: h.at, ..Default::default() };
                    m.append(l);
                }
            }
            Err(e) => crate::warn!("memory.jsonl illisible : {e}"),
        }
        m
    }

    fn append(&mut self, l: Listen) {
        if let Ok(s) = serde_json::to_string(&l) {
            let r = std::fs::OpenOptions::new().create(true).append(true).open(&self.path).and_then(|mut f| f.write_all(format!("{s}\n").as_bytes()));
            if let Err(e) = r { crate::warn!("Mémoire non enregistrée : {e}"); }
        }
        self.list.push(l);
    }

    /// Writes the listen in progress (track change, long pause, quit).
    pub fn finish(&mut self) -> bool {
        let Some(c) = self.cur.take() else { return false };
        if c.secs < MIN_SECS { return false; }
        let mut l = c.l;
        l.secs = c.secs.round() as u32;
        self.append(l);
        true
    }

    /// Follows the player. Returns true when the plants may have changed.
    pub fn tick(&mut self, s: &Snapshot, a: &AudioState, color: Option<[f32; 3]>) -> bool {
        let now = Instant::now();
        // The PC may have slept: a long gap is not listening time.
        let dt = now.duration_since(self.last).as_secs_f32();
        let dt = if dt > 5.0 { 0.0 } else { dt };
        self.last = now;
        let valid = self.enabled && s.has_session && !s.title.is_empty() && s.title != "En attente";
        let mut changed = false;
        if self.cur.as_ref().map_or(false, |c| !valid || c.l.title != s.title || c.l.artist != s.artist || now.duration_since(c.last_play) > PAUSE) {
            changed = self.finish();
        }
        if !valid || !s.playing { return changed; }
        let c = self.cur.get_or_insert_with(|| Current {
            l: Listen { title: s.title.clone(), artist: s.artist.clone(), app: s.app.clone(), at: crate::history::now(), ..Default::default() },
            secs: 0.0, heard: 0.0, bpm_t: 0.0, last_play: now });
        let before = c.secs;
        c.secs += dt;
        c.last_play = now;
        if a.level > 0.02 && dt > 0.0 {
            c.heard += dt;
            let k = dt / c.heard;
            c.l.bass += (a.bass - c.l.bass) * k;
            c.l.mid += (a.mid - c.l.mid) * k;
            c.l.treble += (a.treble - c.l.treble) * k;
        }
        if a.bpm > 0.0 && dt > 0.0 {
            c.bpm_t += dt;
            c.l.bpm += (a.bpm - c.l.bpm) * dt / c.bpm_t;
        }
        // The cover's colours arrive with the track transition: take them a little later.
        if c.secs > 3.0 { if let Some(col) = color { c.l.color = col.map(|v| (v.clamp(0.0, 1.0) * 255.0) as u8); } }
        changed || (before < MIN_SECS && c.secs >= MIN_SECS)
    }

    /// One plant per artist, in the order they were first heard (so a plant never moves).
    /// Also returns the index of `artist`.
    pub fn plants(&self, artist: &str) -> (Vec<Plant>, Option<usize>) {
        let now = crate::history::now();
        let mut idx: HashMap<String, usize> = HashMap::new();
        let mut out: Vec<(Plant, f32)> = Vec::new();
        let cur = self.cur.as_ref().filter(|c| c.secs >= MIN_SECS).map(|c| Listen { secs: c.secs as u32, ..c.l.clone() });
        for l in self.list.iter().chain(cur.iter()) {
            let key = artist_key(&l.artist);
            if key.is_empty() { continue; }
            let i = *idx.entry(key.clone()).or_insert_with(|| {
                out.push((Plant { seed: hash(&key), secs: 0.0, plays: 0, bass: 0.0, mid: 0.0, treble: 0.0, color: [0.0; 3], idle_days: 0.0 }, 0.0));
                out.len() - 1
            });
            let (p, w) = &mut out[i];
            p.secs += l.secs as f32;
            p.plays += 1;
            p.idle_days = now.saturating_sub(l.at) as f32 / 86400.0;
            if l.bass + l.mid + l.treble > 0.0 {
                *w += l.secs as f32;
                let k = l.secs as f32 / w.max(1.0);
                p.bass += (l.bass - p.bass) * k;
                p.mid += (l.mid - p.mid) * k;
                p.treble += (l.treble - p.treble) * k;
            }
            if l.color != [0; 3] { p.color = l.color.map(|v| v as f32 / 255.0); }
        }
        let cur = idx.get(&artist_key(artist)).copied();
        (out.into_iter().map(|x| x.0).collect(), cur)
    }
}

/// Invented artists, only for tests (--demo-world N): nothing is saved.
pub fn demo(n: usize) -> Vec<Plant> {
    (0..n).map(|i| {
        let seed = hash(&format!("demo{i}"));
        let f = |k: u32| (seed.rotate_left(k * 7) % 1000) as f32 / 1000.0;
        Plant { seed, secs: 60.0 * (1.0 + 600.0 * f(1).powi(5)), plays: 1 + (f(2) * 14.0) as u32,
                bass: 0.2 + 0.5 * f(3), mid: 0.2 + 0.5 * f(4), treble: 0.2 + 0.5 * f(5), color: [f(1), f(2), f(3)], idle_days: 80.0 * f(4) }
    }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snap(title: &str, artist: &str) -> Snapshot {
        Snapshot { has_session: true, playing: true, title: title.into(), artist: artist.into(), ..Default::default() }
    }
    fn mem(name: &str) -> Memory {
        let path = std::env::temp_dir().join(format!("wallmusic-{}-{name}.jsonl", std::process::id()));
        let _ = std::fs::remove_file(&path);
        Memory::load(path, true, &[])
    }
    fn play(m: &mut Memory, s: &Snapshot, secs: usize) {
        let mut a = AudioState::default();
        (a.level, a.bass, a.mid, a.treble) = (0.5, 0.6, 0.3, 0.1);
        for _ in 0..secs { m.last = Instant::now() - Duration::from_secs(1); m.tick(s, &a, Some([1.0, 0.0, 0.0])); }
    }

    #[test]
    fn records_and_reloads() {
        let mut m = mem("reload");
        play(&mut m, &snap("A", "Artiste"), 30);
        play(&mut m, &snap("B", "ARTISTE - Topic"), 5); // too short, but it ends A
        play(&mut m, &snap("C", "Autre"), 25);
        assert_eq!(m.plants("autre").1, Some(1)); // the listen in progress counts
        m.finish();
        let again = Memory::load(m.path.clone(), true, &[]);
        let _ = std::fs::remove_file(&m.path);
        assert_eq!(again.list, m.list);
        assert_eq!(again.list.len(), 2);
        assert!((29..=31).contains(&again.list[0].secs));
        assert!((again.list[0].bass - 0.6).abs() < 0.01);
        assert_eq!(again.list[0].color, [255, 0, 0]);
    }

    #[test]
    fn damaged_line_is_skipped_and_disabled_records_nothing() {
        assert_eq!(parse("{\"title\":\"a\"}\n{\"tit\n{\"title\":\"b\"}\n").len(), 2);
        let mut m = mem("off");
        m.enabled = false;
        play(&mut m, &snap("A", "X"), 30);
        assert!(!m.finish() && !m.path.exists());
    }
}
