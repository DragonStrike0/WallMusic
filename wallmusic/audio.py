import logging
import math
import time
from collections import deque

import numpy as np
import pyaudiowpatch as pyaudio
from PyQt5.QtCore import QThread, pyqtSignal

log = logging.getLogger("wallmusic")

CHUNK = 1024
FFT_SIZE = 2048
N_BANDS = 16
BAND_KEYS = ("level", "bass", "mid", "treble")


class AudioThread(QThread):
    """
    WASAPI loopback capture + analysis. Emits ~43 dicts/s while sound plays:
    level/bass/mid/treble (0..1, auto-gained), spectrum (16 log bands), beat (bool), bpm (float or 0).
    """
    audio_signal = pyqtSignal(dict)

    NO_DATA_REOPEN_S = 5.0  # no data for this long: device may have changed, reopen the default one

    def __init__(self):
        super().__init__()
        self._running = True

    def stop(self):
        self._running = False

    def _open(self, pa):
        d = pa.get_default_wasapi_loopback()
        log.info("Capture audio : %s (%d Hz, %d canaux)", d["name"], int(d["defaultSampleRate"]),
                 d["maxInputChannels"])
        s = pa.open(format=pyaudio.paInt16, channels=d["maxInputChannels"], rate=int(d["defaultSampleRate"]),
                    input=True, input_device_index=d["index"], frames_per_buffer=CHUNK)
        return s, int(d["defaultSampleRate"]), d["maxInputChannels"]

    def run(self):
        while self._running:
            pa = pyaudio.PyAudio()  # recreated each time so PortAudio sees new devices
            stream = None
            try:
                stream, rate, channels = self._open(pa)
                self._capture(stream, rate, channels)
            except Exception as e:
                log.warning("Erreur audio, nouvelle tentative : %s", e)
                self.msleep(1000)
            finally:
                try:
                    if stream is not None:
                        stream.stop_stream()
                        stream.close()
                except Exception:
                    pass
                pa.terminate()

    def _capture(self, stream, rate, channels):
        freqs = np.fft.rfftfreq(FFT_SIZE, 1.0 / rate)
        bands = {
            "bass": (freqs >= 20) & (freqs < 150),
            "mid": (freqs >= 150) & (freqs < 2000),
            "treble": (freqs >= 2000) & (freqs < 10000),
        }
        # 16 log-spaced bands from 40 Hz to 16 kHz for the spectrum display
        edges = np.geomspace(40, min(16000, rate / 2 - 1), N_BANDS + 1)
        band_idx = [np.where((freqs >= lo) & (freqs < hi))[0] for lo, hi in zip(edges[:-1], edges[1:])]
        band_idx = [ix if len(ix) else np.array([int(np.argmin(np.abs(freqs - lo)))])
                    for ix, lo in zip(band_idx, edges[:-1])]

        window = np.hanning(FFT_SIZE).astype(np.float32)
        buf = np.zeros(FFT_SIZE, dtype=np.float32)
        peaks = {"level": 1e-3, "bass": 1e-3, "mid": 1e-3, "treble": 1e-3}
        # Floors low enough for quiet listening: the loopback is captured AFTER the Windows volume.
        peak_floor = {"level": 1e-4, "bass": 0.02, "mid": 0.01, "treble": 0.002}
        spec_peaks = np.full(N_BANDS, 1e-3, dtype=np.float32)
        bass_hist = deque(maxlen=43)
        tempo = TempoTracker(rate / CHUNK)
        low, midb = freqs < 200, (freqs >= 200) & (freqs < 8000)
        last_beat = -1.0
        audio_t = 0.0  # audio clock in seconds (independent of processing speed)
        last_data = time.monotonic()
        silence = {"level": 0.0, "bass": 0.0, "mid": 0.0, "treble": 0.0,
                   "spectrum": [0.0] * N_BANDS, "beat": False, "bpm": 0.0}

        while self._running:
            if stream.get_read_available() < CHUNK:
                if time.monotonic() - last_data > self.NO_DATA_REOPEN_S:
                    return  # silence or dead device: reopen on the current default device
                self.msleep(5)
                continue
            raw = np.frombuffer(stream.read(CHUNK, exception_on_overflow=False), dtype=np.int16)
            last_data = time.monotonic()
            audio_t += CHUNK / rate

            mono = raw.reshape(-1, channels).mean(axis=1).astype(np.float32) / 32768.0
            buf = np.roll(buf, -len(mono))
            buf[-len(mono):] = mono

            rms = float(np.sqrt(np.mean(mono ** 2)))
            if rms < 3e-6:  # digital silence (paused)
                self.audio_signal.emit(silence)
                continue

            spec = np.abs(np.fft.rfft(buf * window))
            vals = {"level": rms}
            for name, mask in bands.items():
                vals[name] = float(np.sqrt(np.mean(spec[mask] ** 2)))

            # Auto-gain: divide by a decaying peak (halves in ~3 s), with a floor so noise stays small.
            # The power curve adds contrast: loud moments stand out instead of everything sitting near 1.
            out, ratio = {}, {}
            for k, v in vals.items():
                peaks[k] = max(v, peaks[k] * 0.995, peak_floor[k])
                ratio[k] = min(1.0, v / peaks[k])
                out[k] = ratio[k] ** 1.5

            sb = np.array([np.sqrt(np.mean(spec[ix] ** 2)) for ix in band_idx], dtype=np.float32)
            spec_peaks = np.maximum(np.maximum(sb, spec_peaks * 0.995), 0.002)
            out["spectrum"] = (np.clip(sb / spec_peaks, 0, 1) ** 1.5).tolist()

            # Beat: bass energy clearly above its average over the last second.
            avg = (sum(bass_hist) / len(bass_hist)) if bass_hist else 0.0
            bass_hist.append(vals["bass"])
            beat = (len(bass_hist) > 10 and vals["bass"] > avg * 1.5 and ratio["bass"] > 0.35
                    and audio_t - last_beat > 0.25)
            if beat:
                last_beat = audio_t
            out["beat"] = beat
            out["bpm"] = tempo.add(spec, low, midb)
            self.audio_signal.emit(out)


class TempoTracker:
    """Tempo from the autocorrelation of the spectral flux (onset strength) over the last 8 s,
    weighted toward common tempos (log-gaussian prior centred on 120 BPM)."""

    def __init__(self, fps, seconds=8.0):
        self.fps = fps
        self.flux = deque(maxlen=int(fps * seconds))
        self.prev = None
        self.bpm = 0.0
        self._n = 0

    def add(self, spec, freqs_low, freqs_mid):
        logspec = np.log1p(1000.0 * spec)
        if self.prev is not None:
            d = np.maximum(0.0, logspec - self.prev)
            self.flux.append(float(d[freqs_low].sum() * 2.0 + d[freqs_mid].sum() * 0.3))
        self.prev = logspec
        self._n += 1
        if self._n % int(self.fps) == 0 and len(self.flux) >= self.flux.maxlen * 0.75:
            self.bpm = self._estimate(np.array(self.flux))
        return self.bpm

    def _estimate(self, x):
        x = x - x.mean()
        if not np.any(x):
            return 0.0
        ac = np.correlate(x, x, "full")[len(x) - 1:]
        lo, hi = int(self.fps * 60 / 180), int(self.fps * 60 / 70) + 1
        best, best_lag = -1e18, 0
        for lag in range(lo, min(hi, len(ac) // 2)):
            bpm = 60 * self.fps / lag
            w = math.exp(-0.5 * (math.log2(bpm / 120.0) / 0.5) ** 2)
            score = (ac[lag] + 0.5 * ac[2 * lag]) * w
            if score > best:
                best, best_lag = score, lag
        if best_lag == 0 or ac[best_lag] <= 0.1 * ac[0]:
            return 0.0  # no clear periodicity (ambient, speech...)
        a, b, c = ac[best_lag - 1], ac[best_lag], ac[best_lag + 1]
        den = a - 2 * b + c
        off = 0.5 * (a - c) / den if den else 0.0
        return round(60 * self.fps / (best_lag + off), 1)


class AudioState:
    """
    Receives raw analysis from the audio thread and exposes smoothed values to the effects (GUI thread).
    level/bass/mid/treble/beat/spectrum like the thread, plus:
      energy: slow average of the loudness (the "mood" of the track, 0..1)
      bpm: tempo or 0, pulse: 1 on each beat of the tempo then decays (keeps going between detected beats)
    """

    def __init__(self):
        self.level = self.bass = self.mid = self.treble = 0.0
        self.beat = 0.0
        self.energy = 0.0
        self.bpm = 0.0
        self.spectrum = np.zeros(N_BANDS, dtype=np.float32)
        self._target = {k: 0.0 for k in BAND_KEYS}
        self._target_spec = np.zeros(N_BANDS, dtype=np.float32)
        self._last_rx = 0.0
        self._beat_anchor = 0.0
        self._last_anchor_set = 0.0

    def on_data(self, d):
        self._target = d
        self._target_spec = np.asarray(d.get("spectrum", self._target_spec), dtype=np.float32)
        self._last_rx = time.monotonic()
        self.bpm = d.get("bpm", 0.0)
        if d.get("beat"):
            self.beat = 1.0
            now = self._last_rx
            if self.bpm > 0 and now - self._last_anchor_set < 4 * 60.0 / self.bpm:
                period = 60.0 / self.bpm
                phase = ((now - self._beat_anchor) % period) / period
                if phase < 0.2 or phase > 0.8:  # on the grid: nudge it (ignore off-beat bass notes)
                    err = phase if phase < 0.5 else phase - 1.0
                    self._beat_anchor += err * period * 0.5
                    self._last_anchor_set = now
            else:
                self._beat_anchor = self._last_anchor_set = now

    def tick(self, dt):
        if dt <= 0:
            return
        # WASAPI loopback delivers nothing during silence: fade out instead of freezing.
        if time.monotonic() - self._last_rx > 0.25:
            self._target = {k: 0.0 for k in BAND_KEYS}
            self._target_spec = np.zeros(N_BANDS, dtype=np.float32)
            self.bpm = 0.0
        attack = 1 - math.exp(-dt / 0.03)
        release = 1 - math.exp(-dt / 0.25)
        for k in BAND_KEYS:
            cur, tgt = getattr(self, k), self._target.get(k, 0.0)
            setattr(self, k, cur + (tgt - cur) * (attack if tgt > cur else release))
        k = np.where(self._target_spec > self.spectrum, attack, 1 - math.exp(-dt / 0.15))
        self.spectrum += (self._target_spec - self.spectrum) * k
        self.beat *= math.exp(-dt / 0.18)
        self.energy += (self.level - self.energy) * (1 - math.exp(-dt / 6.0))

    @property
    def pulse(self):
        """Tempo-locked pulse: falls back to the detected-beat flash when the tempo is unknown."""
        if self.bpm <= 0:
            return self.beat
        period = 60.0 / self.bpm
        phase = ((time.monotonic() - self._beat_anchor) % period) / period
        return math.exp(-phase * 5.0)

    @property
    def mood(self):
        """Speed multiplier from the track's energy: calm tracks slow down, intense ones speed up."""
        return 0.6 + 1.0 * min(1.0, self.energy * 2.5)


class ScaledAudio:
    """View on an AudioState with the user's intensity applied."""

    def __init__(self, audio, k):
        self._a, self._k = audio, k

    def __getattr__(self, name):
        v = getattr(self._a, name)
        if name in ("level", "bass", "mid", "treble", "beat", "pulse"):
            return min(1.0, v * self._k)
        if name == "spectrum":
            return np.minimum(1.0, v * self._k)
        return v


class IdleAudio:
    """Gentle motion when nothing is playing."""
    level, bass, mid, treble, beat, pulse, energy, bpm, mood = 0.05, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.7
    spectrum = np.zeros(N_BANDS, dtype=np.float32)


AUDIO = AudioState()
