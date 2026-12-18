//! WASAPI loopback capture + analysis thread, and the smoothed audio state used by the renderer.
use crate::fft::Fft;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use windows::core::Interface;
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::*;

pub const N_BANDS: usize = 16;
const CHUNK: usize = 1024;
const FFT_SIZE: usize = 2048;
/// Oscilloscope: 128 points (as 32 x 4 so the arrays keep Default).
pub const WAVE_N: usize = 128;
const WAVE_SPAN: usize = 768;

/// Latest analysis, written by the capture thread.
#[derive(Clone, Copy, Default)]
pub struct Analysis {
    pub level: f32,
    pub bass: f32,
    pub mid: f32,
    pub treble: f32,
    pub spectrum: [f32; N_BANDS],
    /// Latest waveform, triggered on a rising zero crossing so it stands still, about -1..1.
    pub wave: [[f32; 4]; 32],
    pub beat_count: u64,
    pub bpm: f32,
    pub at: Option<Instant>,
}

pub type Shared = Arc<Mutex<Analysis>>;

pub fn start(stop: Arc<AtomicBool>) -> Shared {
    let shared: Shared = Arc::new(Mutex::new(Analysis::default()));
    let s2 = shared.clone();
    std::thread::Builder::new()
        .name("audio".into())
        .stack_size(256 * 1024)
        .spawn(move || {
            unsafe { let _ = CoInitializeEx(None, COINIT_MULTITHREADED); }
            while !stop.load(Ordering::Relaxed) {
                if let Err(e) = capture(&s2, &stop) {
                    crate::warn!("Erreur audio, nouvelle tentative : {e}");
                    std::thread::sleep(Duration::from_secs(1));
                }
            }
        })
        .expect("audio thread");
    shared
}

fn default_device_id(en: &IMMDeviceEnumerator) -> Option<String> {
    unsafe {
        let dev = en.GetDefaultAudioEndpoint(eRender, eConsole).ok()?;
        let id = dev.GetId().ok()?;
        let s = id.to_string().ok();
        CoTaskMemFree(Some(id.0 as _));
        s
    }
}

fn capture(shared: &Shared, stop: &AtomicBool) -> windows::core::Result<()> {
    unsafe {
        let en: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let device = en.GetDefaultAudioEndpoint(eRender, eConsole)?;
        let dev_id = default_device_id(&en);
        let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
        let fmt = client.GetMixFormat()?;
        let channels = (*fmt).nChannels as usize;
        let rate = (*fmt).nSamplesPerSec as f32;
        let bits = (*fmt).wBitsPerSample;
        // Float unless the format is plain 16-bit PCM (loopback mix formats are float in practice).
        let is_float = !((*fmt).wFormatTag == 1 && bits == 16);
        client.Initialize(AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_LOOPBACK, 2_000_000, 0, fmt, None)?;
        CoTaskMemFree(Some(fmt as _));
        let cap: IAudioCaptureClient = client.GetService()?;
        client.Start()?;
        crate::info!("Capture audio : {} Hz, {} canaux", rate as u32, channels);

        let mut an = Analyzer::new(rate);
        let mut pending: Vec<f32> = Vec::with_capacity(CHUNK * 4);
        let mut last_check = Instant::now();
        let result = loop {
            if stop.load(Ordering::Relaxed) { break Ok(()); }
            std::thread::sleep(Duration::from_millis(10));
            // Default output changed (headphones...)? Reopen on the new one.
            if last_check.elapsed() > Duration::from_secs(2) {
                last_check = Instant::now();
                if default_device_id(&en) != dev_id { break Ok(()); }
            }
            loop {
                let n = match cap.GetNextPacketSize() { Ok(n) => n, Err(e) => return Err(e) };
                if n == 0 { break; }
                let mut data = std::ptr::null_mut();
                let mut frames = 0u32;
                let mut flags = 0u32;
                cap.GetBuffer(&mut data, &mut frames, &mut flags, None, None)?;
                let silent = flags & (AUDCLNT_BUFFERFLAGS_SILENT.0 as u32) != 0;
                for f in 0..frames as usize {
                    let mut sum = 0.0f32;
                    if !silent {
                        for c in 0..channels {
                            let i = f * channels + c;
                            sum += if is_float { *(data as *const f32).add(i) }
                                   else { *(data as *const i16).add(i) as f32 / 32768.0 };
                        }
                    }
                    pending.push(sum / channels as f32);
                }
                cap.ReleaseBuffer(frames)?;
            }
            while pending.len() >= CHUNK {
                let out = an.process(&pending[..CHUNK]);
                pending.drain(..CHUNK);
                let mut s = shared.lock().unwrap();
                let beats = s.beat_count + out.1 as u64;
                *s = Analysis { beat_count: beats, at: Some(Instant::now()), ..out.0 };
            }
        };
        let _ = client.Stop();
        result
    }
}

struct Analyzer {
    rate: f32,
    fft: Fft,
    buf: Vec<f32>,
    spec: Vec<f32>,
    log_prev: Vec<f32>,
    peaks: [f32; 4],
    spec_peaks: [f32; N_BANDS],
    band_idx: Vec<(usize, usize)>,
    bass_hist: VecDeque<f32>,
    flux: VecDeque<f32>,
    audio_t: f32,
    last_beat: f32,
    bpm: f32,
    n: u64,
    wave_peak: f32,
}

const PEAK_FLOOR: [f32; 4] = [1e-4, 0.02, 0.01, 0.002]; // level, bass, mid, treble (low: captured after the Windows volume)

impl Analyzer {
    fn new(rate: f32) -> Analyzer {
        let bin_hz = rate / FFT_SIZE as f32;
        let edges: Vec<f32> = (0..=N_BANDS)
            .map(|i| 40.0 * ((16000.0f32.min(rate / 2.0 - 1.0)) / 40.0).powf(i as f32 / N_BANDS as f32))
            .collect();
        let band_idx = (0..N_BANDS)
            .map(|i| {
                let lo = (edges[i] / bin_hz).ceil() as usize;
                let hi = ((edges[i + 1] / bin_hz).ceil() as usize).max(lo + 1);
                (lo, hi.min(FFT_SIZE / 2))
            })
            .collect();
        Analyzer {
            rate, fft: Fft::new(FFT_SIZE), buf: vec![0.0; FFT_SIZE], spec: vec![0.0; FFT_SIZE / 2 + 1],
            log_prev: vec![0.0; FFT_SIZE / 2 + 1], peaks: [1e-3; 4], spec_peaks: [1e-3; N_BANDS], band_idx,
            bass_hist: VecDeque::with_capacity(44), flux: VecDeque::with_capacity(400), audio_t: 0.0,
            last_beat: -1.0, bpm: 0.0, n: 0, wave_peak: 1e-3,
        }
    }

    fn band_rms(&self, lo_hz: f32, hi_hz: f32) -> f32 {
        let bin_hz = self.rate / FFT_SIZE as f32;
        let (lo, hi) = ((lo_hz / bin_hz).ceil() as usize, ((hi_hz / bin_hz).ceil() as usize).min(FFT_SIZE / 2));
        let s: f32 = self.spec[lo..hi].iter().map(|v| v * v).sum();
        (s / (hi - lo).max(1) as f32).sqrt()
    }

    /// Returns (analysis, beat?)
    fn process(&mut self, mono: &[f32]) -> (Analysis, bool) {
        self.audio_t += CHUNK as f32 / self.rate;
        self.buf.copy_within(CHUNK.., 0);
        self.buf[FFT_SIZE - CHUNK..].copy_from_slice(mono);
        let rms = (mono.iter().map(|v| v * v).sum::<f32>() / mono.len() as f32).sqrt();
        if rms < 3e-6 {
            return (Analysis::default(), false); // digital silence (paused)
        }
        let buf = std::mem::take(&mut self.buf);
        let mut spec = std::mem::take(&mut self.spec);
        self.fft.magnitudes(&buf, &mut spec);
        self.buf = buf;
        self.spec = spec;

        let vals = [rms, self.band_rms(20.0, 150.0), self.band_rms(150.0, 2000.0), self.band_rms(2000.0, 10000.0)];
        let mut ratio = [0.0f32; 4];
        let mut out = [0.0f32; 4];
        for k in 0..4 {
            // Auto-gain against a decaying peak (halves in ~3 s); the power curve adds contrast.
            self.peaks[k] = vals[k].max(self.peaks[k] * 0.995).max(PEAK_FLOOR[k]);
            ratio[k] = (vals[k] / self.peaks[k]).min(1.0);
            out[k] = ratio[k].powf(1.5);
        }
        let mut spectrum = [0.0f32; N_BANDS];
        for (i, &(lo, hi)) in self.band_idx.iter().enumerate() {
            let s: f32 = self.spec[lo..hi].iter().map(|v| v * v).sum();
            let v = (s / (hi - lo) as f32).sqrt();
            self.spec_peaks[i] = v.max(self.spec_peaks[i] * 0.995).max(0.002);
            spectrum[i] = (v / self.spec_peaks[i]).min(1.0).powf(1.5);
        }

        // Beat: bass energy clearly above its average over the last second.
        let avg = if self.bass_hist.is_empty() { 0.0 } else { self.bass_hist.iter().sum::<f32>() / self.bass_hist.len() as f32 };
        if self.bass_hist.len() >= 43 { self.bass_hist.pop_front(); }
        self.bass_hist.push_back(vals[1]);
        let beat = self.bass_hist.len() > 10 && vals[1] > avg * 1.5 && ratio[1] > 0.35 && self.audio_t - self.last_beat > 0.25;
        if beat { self.last_beat = self.audio_t; }

        // Tempo: spectral flux autocorrelation over 8 s, re-estimated once per second.
        let bin_hz = self.rate / FFT_SIZE as f32;
        let mut f = 0.0;
        for k in 0..self.spec.len() {
            let l = (1.0 + 1000.0 * self.spec[k]).ln();
            let d = (l - self.log_prev[k]).max(0.0);
            let hz = k as f32 * bin_hz;
            if hz < 200.0 { f += d * 2.0 } else if hz < 8000.0 { f += d * 0.3 }
            self.log_prev[k] = l;
        }
        let fps = self.rate / CHUNK as f32;
        let cap = (fps * 8.0) as usize;
        if self.flux.len() >= cap { self.flux.pop_front(); }
        self.flux.push_back(f);
        self.n += 1;
        if self.n % fps as u64 == 0 && self.flux.len() as f32 >= cap as f32 * 0.75 {
            self.bpm = estimate_tempo(self.flux.make_contiguous(), fps);
        }

        let wave = self.waveform();
        (Analysis { level: out[0], bass: out[1], mid: out[2], treble: out[3], spectrum, wave, beat_count: 0, bpm: self.bpm, at: None }, beat)
    }

    /// WAVE_SPAN recent samples starting at the steepest rising zero crossing, averaged down to WAVE_N points.
    fn waveform(&mut self) -> [[f32; 4]; 32] {
        let b = &self.buf;
        let end = FFT_SIZE - WAVE_SPAN;
        let mut start = end;
        let mut best = 0.0;
        for i in (end.saturating_sub(700)).max(1)..end {
            if b[i - 1] < 0.0 && b[i] >= 0.0 && b[i] - b[i - 1] > best { best = b[i] - b[i - 1]; start = i; }
        }
        let step = WAVE_SPAN / WAVE_N;
        let mut pts = [0.0f32; WAVE_N];
        let mut mx = 0.0f32;
        for (k, p) in pts.iter_mut().enumerate() {
            let s = &b[start + k * step..start + (k + 1) * step];
            *p = s.iter().sum::<f32>() / step as f32;
            mx = mx.max(p.abs());
        }
        self.wave_peak = mx.max(self.wave_peak * 0.99).max(1e-3);
        let mut out = [[0.0f32; 4]; 32];
        for (k, p) in pts.iter().enumerate() { out[k / 4][k % 4] = p / self.wave_peak * 0.9; }
        out
    }
}

fn estimate_tempo(x: &[f32], fps: f32) -> f32 {
    let mean = x.iter().sum::<f32>() / x.len() as f32;
    let x: Vec<f32> = x.iter().map(|v| v - mean).collect();
    let ac = |lag: usize| -> f32 { x[..x.len() - lag].iter().zip(&x[lag..]).map(|(a, b)| a * b).sum() };
    let ac0 = ac(0);
    if ac0 <= 0.0 { return 0.0; }
    let (lo, hi) = ((fps * 60.0 / 180.0) as usize, (fps * 60.0 / 70.0) as usize + 1);
    let mut best = (f32::MIN, 0usize);
    for lag in lo..hi.min(x.len() / 2) {
        let bpm = 60.0 * fps / lag as f32;
        let w = (-0.5 * ((bpm / 120.0).log2() / 0.5).powi(2)).exp(); // prefer common tempos
        let score = (ac(lag) + 0.5 * ac(2 * lag)) * w;
        if score > best.0 { best = (score, lag); }
    }
    let lag = best.1;
    if lag == 0 || ac(lag) <= 0.1 * ac0 { return 0.0; }
    let (a, b, c) = (ac(lag - 1), ac(lag), ac(lag + 1));
    let den = a - 2.0 * b + c;
    let off = if den != 0.0 { 0.5 * (a - c) / den } else { 0.0 };
    ((60.0 * fps / (lag as f32 + off)) * 10.0).round() / 10.0
}

/// Smoothed values for the effects (UI thread).
#[derive(Default)]
pub struct AudioState {
    pub level: f32,
    pub bass: f32,
    pub mid: f32,
    pub treble: f32,
    /// Slow versions (soft attack and release) for calm effects.
    pub bass_s: f32,
    pub mid_s: f32,
    pub beat: f32,
    pub energy: f32,
    pub bpm: f32,
    pub spectrum: [f32; N_BANDS],
    pub wave: [[f32; 4]; 32],
    beats_seen: u64,
    anchor: Option<Instant>,
    anchor_set: Option<Instant>,
}

fn approach(cur: &mut f32, tgt: f32, dt: f32, attack: f32, release: f32) {
    let tau = if tgt > *cur { attack } else { release };
    *cur += (tgt - *cur) * (1.0 - (-dt / tau).exp());
}

impl AudioState {
    pub fn tick(&mut self, a: &Analysis, dt: f32) {
        let now = Instant::now();
        let fresh = a.at.map_or(false, |t| now.duration_since(t) < Duration::from_millis(250));
        let t = if fresh { *a } else { Analysis::default() }; // loopback sends nothing during silence: fade out
        approach(&mut self.level, t.level, dt, 0.03, 0.25);
        approach(&mut self.bass, t.bass, dt, 0.03, 0.25);
        approach(&mut self.mid, t.mid, dt, 0.03, 0.25);
        approach(&mut self.treble, t.treble, dt, 0.03, 0.25);
        approach(&mut self.bass_s, t.bass, dt, 0.25, 0.9);
        approach(&mut self.mid_s, t.mid, dt, 0.35, 1.2);
        for i in 0..N_BANDS {
            approach(&mut self.spectrum[i], t.spectrum[i], dt, 0.03, 0.15);
        }
        let k = 1.0 - (-dt / 0.03).exp();
        for i in 0..32 { for j in 0..4 { self.wave[i][j] += (t.wave[i][j] - self.wave[i][j]) * k; } }
        self.bpm = if fresh { a.bpm } else { 0.0 };
        if a.beat_count != self.beats_seen {
            self.beats_seen = a.beat_count;
            if fresh {
                self.beat = 1.0;
                self.on_beat(now);
            }
        }
        self.beat *= (-dt / 0.18).exp();
        self.energy += (self.level - self.energy) * (1.0 - (-dt / 6.0).exp());
    }

    fn on_beat(&mut self, now: Instant) {
        // Keep the tempo grid on the downbeats: ignore off-beat bass notes.
        if self.bpm > 0.0 {
            if let (Some(anchor), Some(set)) = (self.anchor, self.anchor_set) {
                let period = 60.0 / self.bpm;
                if now.duration_since(set).as_secs_f32() < 4.0 * period {
                    let phase = (now.duration_since(anchor).as_secs_f32() % period) / period;
                    if phase < 0.2 || phase > 0.8 {
                        let err = if phase < 0.5 { phase } else { phase - 1.0 };
                        let shift = Duration::from_secs_f32((err * period * 0.5).abs());
                        self.anchor = Some(if err > 0.0 { anchor + shift } else { anchor - shift });
                        self.anchor_set = Some(now);
                    }
                    return;
                }
            }
        }
        self.anchor = Some(now);
        self.anchor_set = Some(now);
    }

    /// Tempo-locked pulse (1 on each beat, decays), or the raw beat flash when the tempo is unknown.
    pub fn pulse(&self) -> f32 {
        match (self.bpm > 0.0, self.anchor) {
            (true, Some(a)) => {
                let period = 60.0 / self.bpm;
                let phase = (Instant::now().duration_since(a).as_secs_f32() % period) / period;
                (-phase * 5.0).exp()
            }
            _ => self.beat,
        }
    }

    /// Speed multiplier from the track's energy (calm tracks slow down).
    pub fn mood(&self) -> f32 { 0.6 + (self.energy * 2.5).min(1.0) }

    pub fn active(&self) -> bool { self.level > 0.01 }
}

#[allow(dead_code)]
fn _assert_send() { fn s<T: Send>() {} s::<Shared>(); let _ = IAudioClient::IID; }
