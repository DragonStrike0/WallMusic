import bisect
import json
import logging
import re
import threading
import urllib.parse
import urllib.request

from PyQt5.QtCore import QObject, pyqtSignal

from . import __version__

log = logging.getLogger("wallmusic")

API = "https://lrclib.net/api"
USER_AGENT = f"WallMusic/{__version__}"
_LRC_LINE = re.compile(r"\[(\d+):(\d+(?:\.\d+)?)\]")
# Noise often found in video / streaming titles
_NOISE = re.compile(r"\s*[\(\[][^)\]]*(official|video|audio|lyric|clip|remaster|visuali[sz]er|live|hd|4k|explicit)"
                    r"[^)\]]*[\)\]]", re.I)
_FEAT = re.compile(r"\s*[\(\[]?\s*\b(feat\.?|ft\.?|featuring)\s[^)\]]*[\)\]]?", re.I)


def parse_lrc(text):
    """'[01:02.34] line' -> sorted [(62.34, 'line'), ...]"""
    lines = []
    for raw in (text or "").splitlines():
        stamps = list(_LRC_LINE.finditer(raw))
        if not stamps:
            continue
        words = _LRC_LINE.sub("", raw).strip()
        for m in stamps:
            lines.append((int(m.group(1)) * 60 + float(m.group(2)), words))
    lines.sort(key=lambda x: x[0])
    return lines


_VERSION = re.compile(r"remaster|live|version|mix|edit|mono|stereo|radio|bonus|demo|acoustic|instrumental", re.I)


def _norm(x):
    return re.sub(r"[^a-z0-9]", "", x.lower())


def _clean_title(t):
    return _FEAT.sub("", _NOISE.sub("", t)).strip(" -")


def _main_artist(a):
    return re.split(r",| & | x | feat\.? | ft\.? ", a, flags=re.I)[0].strip()


def track_candidates(title, artist):
    """Likely (title, artist) pairs for the lyrics search, best first. Handles YouTube-style titles."""
    title, artist = (title or "").strip(), (artist or "").strip()
    artist = re.sub(r"\s*-\s*Topic$|VEVO$", "", artist).strip()
    cands = []
    if " - " in title:
        left, right = (x.strip() for x in title.split(" - ", 1))
        if _VERSION.search(right):          # "Song - Remastered 2011"
            cands.append((_clean_title(left), _main_artist(artist)))
        else:
            split = (_clean_title(right), _main_artist(left))
            as_is = (_clean_title(title), _main_artist(artist))
            # "Artist - Song" uploaded by the artist's channel, or no artist at all: split first
            if not artist or _norm(artist) in _norm(left) or _norm(left) in _norm(artist):
                cands += [split, as_is]
            else:
                cands += [as_is, split]
    else:
        cands.append((_clean_title(title), _main_artist(artist)))
    return [c for i, c in enumerate(cands) if c[0] and c not in cands[:i]]


def clean_track(title, artist):
    c = track_candidates(title, artist)
    return c[0] if c else ("", "")


def _get_json(url):
    req = urllib.request.Request(url, headers={"User-Agent": USER_AGENT})
    with urllib.request.urlopen(req, timeout=8) as r:
        return json.loads(r.read().decode("utf-8"))


def _fetch_one(t, a, duration):
    params = {"track_name": t, "artist_name": a}
    if duration > 0:
        params["duration"] = int(round(duration))
    try:
        data = _get_json(f"{API}/get?" + urllib.parse.urlencode(params))
        if data.get("syncedLyrics"):
            return parse_lrc(data["syncedLyrics"])
    except Exception as e:
        log.debug("lrclib get: %s", e)
    try:
        q = {"track_name": t}
        if a:
            q["artist_name"] = a
        results = _get_json(f"{API}/search?" + urllib.parse.urlencode(q))
        synced = [r for r in results if r.get("syncedLyrics")]
        if duration > 0:
            synced = [r for r in synced if abs((r.get("duration") or 0) - duration) < 15] or []
            synced.sort(key=lambda r: abs((r.get("duration") or 0) - duration))
        if synced:
            return parse_lrc(synced[0]["syncedLyrics"])
    except Exception as e:
        log.debug("lrclib search: %s", e)
    return []


def fetch_lyrics(title, artist, duration):
    """Returns parsed synced lyrics or [] (network errors included)."""
    for t, a in track_candidates(title, artist):
        lines = _fetch_one(t, a, duration)
        if lines:
            return lines
    return []


class LyricsManager(QObject):
    """Fetches synced lyrics on track change (background thread) and answers 'which line now?'."""
    lyrics_ready = pyqtSignal(object)  # list of (t, text)

    def __init__(self, playback):
        super().__init__()
        self.playback = playback
        self.enabled = True
        self.lines = []
        self._times = []
        self._cache = {}
        self._gen = 0
        self.lyrics_ready.connect(self._set_lines)
        playback.track_changed.connect(self.on_track)
        playback.updated.connect(self._maybe_fetch)
        self._pending = None
        self._wait = 0

    def set_enabled(self, enabled):
        self.enabled = enabled
        if not enabled:
            self._set_lines([])
        else:
            self.on_track()

    def on_track(self):
        self._gen += 1
        self._set_lines([])
        p = self.playback
        self._pending = (p.title, p.artist) if (self.enabled and p.has_session and p.title) else None
        self._maybe_fetch()

    def _maybe_fetch(self):
        # Wait for the duration (arrives with the timeline) to pick the right version; ~1 s max.
        if not self._pending:
            return
        key = self._pending
        if self.playback.dur <= 0 and self._wait < 2:
            self._wait += 1
            return
        self._wait = 0
        self._pending = None
        if key in self._cache:
            self._set_lines(self._cache[key])
            return
        gen, dur = self._gen, self.playback.dur

        def work():
            lines = fetch_lyrics(key[0], key[1], dur)
            self._cache[key] = lines
            log.info("Paroles %s : %s - %s", "trouvées" if lines else "introuvables", key[1], key[0])
            if gen == self._gen:
                self.lyrics_ready.emit(lines)

        threading.Thread(target=work, daemon=True).start()

    def _set_lines(self, lines):
        self.lines = lines or []
        self._times = [t for t, _ in self.lines]

    def current(self, pos=None):
        """(current_line, next_line, seconds_into_line) or None when no lyrics."""
        if not self.lines or self.playback.dur <= 0:  # no timeline from the app: cannot sync
            return None
        pos = self.playback.position() if pos is None else pos
        i = bisect.bisect_right(self._times, pos + 0.15) - 1
        if i < 0:
            return "", self.lines[0][1], 0.0
        nxt = self.lines[i + 1][1] if i + 1 < len(self.lines) else ""
        return self.lines[i][1], nxt, pos - self.lines[i][0]
