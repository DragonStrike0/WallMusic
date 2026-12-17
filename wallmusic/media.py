import asyncio
import logging
import time
from datetime import datetime, timezone

import win32api
import win32con
from PyQt5.QtCore import QObject, QThread, pyqtSignal
from winsdk.windows.media.control import (
    GlobalSystemMediaTransportControlsSessionManager as MediaManager,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus as PlaybackStatus)
from winsdk.windows.storage.streams import DataReader

from .palette import default_palette, get_palette_from_image

log = logging.getLogger("wallmusic")


def send_media_key(key_code):
    win32api.keybd_event(key_code, 0, 0, 0)
    win32api.keybd_event(key_code, 0, win32con.KEYEVENTF_KEYUP, 0)


_FALLBACK_KEYS = {"play_pause": win32con.VK_MEDIA_PLAY_PAUSE,
                  "next": win32con.VK_MEDIA_NEXT_TRACK,
                  "prev": win32con.VK_MEDIA_PREV_TRACK}


def _to_utc(dt):
    return dt.replace(tzinfo=timezone.utc) if dt.tzinfo is None else dt


class PlaybackState(QObject):
    """What is playing, shared by the card, the wallpapers and the lyrics (GUI thread)."""
    track_changed = pyqtSignal()   # title/artist/cover changed
    updated = pyqtSignal()         # any update (position, play state...)
    palette_changed = pyqtSignal(dict)

    def __init__(self):
        super().__init__()
        self.title, self.artist, self.cover = "", "", None
        self.playing = False
        self.pos, self.dur, self._rx = 0.0, 0.0, time.monotonic()
        self.has_session = False
        self.last_playing_time = time.monotonic()

    def on_data(self, d):
        self.has_session = d.get("session", False)
        self.playing = d.get("playing", False)
        if self.playing:
            self.last_playing_time = time.monotonic()
        self.pos, self.dur, self._rx = d.get("pos", 0.0), d.get("dur", 0.0), time.monotonic()
        changed = d.get("track_changed", False)
        if changed:
            self.title, self.artist, self.cover = d.get("t", ""), d.get("a", ""), d.get("c")
        if changed:
            self.track_changed.emit()
        self.updated.emit()

    def position(self):
        """Current position in seconds, extrapolated between updates."""
        p = self.pos + ((time.monotonic() - self._rx) if self.playing else 0.0)
        return min(p, self.dur) if self.dur > 0 else p

    def progress(self):
        return None if self.dur <= 0 else max(0.0, min(1.0, self.position() / self.dur))

    def seconds_since_playing(self):
        return 0.0 if self.playing else time.monotonic() - self.last_playing_time


class MediaWorker(QObject):
    """Polls the Windows media session (GSMTC) in an asyncio loop; accepts commands from the GUI thread."""
    data_signal = pyqtSignal(dict)
    palette_signal = pyqtSignal(dict)

    def __init__(self):
        super().__init__()
        self._running = True
        self._loop = None
        self._sess = None
        self._start_s = 0.0

    def stop(self):
        self._running = False

    # --- commands (called from the GUI thread) ---
    def command(self, name, arg=None):
        if self._loop is None or self._sess is None:
            if name in _FALLBACK_KEYS:
                send_media_key(_FALLBACK_KEYS[name])
            return
        asyncio.run_coroutine_threadsafe(self._command(name, arg), self._loop)

    async def _command(self, name, arg):
        sess = self._sess
        try:
            if name == "play_pause":
                ok = await sess.try_toggle_play_pause_async()
            elif name == "next":
                ok = await sess.try_skip_next_async()
            elif name == "prev":
                ok = await sess.try_skip_previous_async()
            elif name == "seek":
                ticks = int((self._start_s + float(arg)) * 10_000_000)  # 100 ns units
                ok = await sess.try_change_playback_position_async(ticks)
            else:
                return
            if not ok and name in _FALLBACK_KEYS:
                send_media_key(_FALLBACK_KEYS[name])
            if not ok and name == "seek":
                log.info("Cette application ne permet pas de changer la position")
        except Exception as e:
            log.warning("Commande %s impossible : %s", name, e)
            if name in _FALLBACK_KEYS:
                send_media_key(_FALLBACK_KEYS[name])

    # --- polling ---
    def _timeline(self, sess, playing):
        """(position_s, duration_s), position extrapolated since the app's last update."""
        try:
            tl = sess.get_timeline_properties()
            start = tl.start_time.total_seconds()
            dur = tl.end_time.total_seconds() - start
            self._start_s = start
            if dur <= 0:
                return 0.0, 0.0
            pos = tl.position.total_seconds() - start
            if playing:
                try:
                    pos += (datetime.now(timezone.utc) - _to_utc(tl.last_updated_time)).total_seconds()
                except Exception:
                    pass
            return max(0.0, min(pos, dur)), dur
        except Exception:
            return 0.0, 0.0

    @staticmethod
    async def _read_thumbnail(info):
        st = await info.thumbnail.open_read_async()
        buf = bytearray(st.size)
        r = DataReader(st.get_input_stream_at(0))
        await r.load_async(st.size)
        r.read_bytes(buf)
        return bytes(buf)

    async def loop(self):
        self._loop = asyncio.get_running_loop()
        mgr = None
        last_key = None
        while self._running:
            try:
                if mgr is None:
                    mgr = await MediaManager.request_async()
                # Asked every time so switching apps (Spotify -> browser...) is followed.
                sess = mgr.get_current_session()
                self._sess = sess
                info = await sess.try_get_media_properties_async() if sess else None
                if not info:
                    d = {"session": False, "playing": False, "pos": 0.0, "dur": 0.0}
                    if last_key is not None:
                        last_key = None
                        d.update({"track_changed": True, "t": "En attente", "a": "", "c": None})
                        self.palette_signal.emit(default_palette())
                    self.data_signal.emit(d)
                else:
                    playing = sess.get_playback_info().playback_status == PlaybackStatus.PLAYING
                    pos, dur = self._timeline(sess, playing)
                    d = {"session": True, "playing": playing, "pos": pos, "dur": dur}
                    key = (info.title, info.artist, sess.source_app_user_model_id)
                    if key != last_key:
                        last_key = key
                        thumb = None
                        if info.thumbnail:
                            try:
                                thumb = await self._read_thumbnail(info)
                            except Exception as e:
                                log.warning("Pochette illisible : %s", e)
                        d.update({"track_changed": True, "t": info.title, "a": info.artist, "c": thumb})
                        self.palette_signal.emit(get_palette_from_image(thumb) if thumb else default_palette())
                        log.info("Lecture : %s - %s", info.artist, info.title)
                    self.data_signal.emit(d)
            except Exception as e:
                log.warning("Erreur média : %s", e)
                mgr = None
                self._sess = None
            await asyncio.sleep(0.5)


class AsyncBridge(QThread):
    def __init__(self, worker):
        super().__init__()
        self.worker = worker

    def run(self):
        loop = asyncio.new_event_loop()
        asyncio.set_event_loop(loop)
        try:
            loop.run_until_complete(self.worker.loop())
        finally:
            loop.close()
