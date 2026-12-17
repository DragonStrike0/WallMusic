//! Windows media session (GSMTC) polling thread: what is playing, its cover, position, and commands.
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use windows::Media::Control::*;
use windows::Storage::Streams::DataReader;
use windows::Win32::System::Com::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;

#[derive(Clone, Default)]
pub struct Snapshot {
    pub has_session: bool,
    pub playing: bool,
    pub title: String,
    pub artist: String,
    pub cover: Option<Arc<Vec<u8>>>,
    pub track_id: u64,
    pub pos: f64,
    pub dur: f64,
    pub at: Option<Instant>,
}

impl Snapshot {
    /// Position extrapolated between updates.
    pub fn position(&self) -> f64 {
        let extra = match (self.playing, self.at) { (true, Some(t)) => t.elapsed().as_secs_f64(), _ => 0.0 };
        let p = self.pos + extra;
        if self.dur > 0.0 { p.min(self.dur) } else { p }
    }
    pub fn progress(&self) -> Option<f32> {
        (self.dur > 0.0).then(|| (self.position() / self.dur).clamp(0.0, 1.0) as f32)
    }
}

pub type Shared = Arc<Mutex<Snapshot>>;

pub enum Cmd { PlayPause, Next, Prev, Seek(f64) }

pub fn start(stop: Arc<AtomicBool>, rx: Receiver<Cmd>) -> Shared {
    let shared: Shared = Arc::new(Mutex::new(Snapshot::default()));
    let s2 = shared.clone();
    std::thread::Builder::new()
        .name("media".into())
        .stack_size(512 * 1024)
        .spawn(move || {
            unsafe { let _ = CoInitializeEx(None, COINIT_MULTITHREADED); }
            run(&s2, &stop, &rx);
        })
        .expect("media thread");
    shared
}

fn media_key(vk: VIRTUAL_KEY) {
    unsafe {
        keybd_event(vk.0 as u8, 0, KEYBD_EVENT_FLAGS(0), 0);
        keybd_event(vk.0 as u8, 0, KEYEVENTF_KEYUP, 0);
    }
}

fn filetime_now() -> i64 {
    unsafe { let ft = windows::Win32::System::SystemInformation::GetSystemTimeAsFileTime(); ((ft.dwHighDateTime as i64) << 32) | ft.dwLowDateTime as i64 }
}

fn read_thumbnail(props: &GlobalSystemMediaTransportControlsSessionMediaProperties) -> windows::core::Result<Vec<u8>> {
    let r = props.Thumbnail()?;
    let stream = r.OpenReadAsync()?.get()?;
    let size = stream.Size()? as u32;
    let reader = DataReader::CreateDataReader(&stream.GetInputStreamAt(0)?)?;
    reader.LoadAsync(size)?.get()?;
    let mut buf = vec![0u8; size as usize];
    reader.ReadBytes(&mut buf)?;
    Ok(buf)
}

fn run(shared: &Shared, stop: &AtomicBool, rx: &Receiver<Cmd>) {
    let mut mgr: Option<GlobalSystemMediaTransportControlsSessionManager> = None;
    let mut last_key: Option<(String, String, String)> = None;
    let mut track_id = 0u64;
    let mut start_s = 0.0f64;
    while !stop.load(Ordering::Relaxed) {
        // Wait up to 500 ms, handling commands as they come.
        match rx.recv_timeout(Duration::from_millis(500)) {
            Ok(cmd) => { command(mgr.as_ref(), cmd, start_s); continue; }
            Err(RecvTimeoutError::Disconnected) => return,
            Err(RecvTimeoutError::Timeout) => {}
        }
        if mgr.is_none() {
            mgr = GlobalSystemMediaTransportControlsSessionManager::RequestAsync().and_then(|op| op.get()).ok();
        }
        let Some(m) = mgr.as_ref() else { continue };
        // Asked every time, so switching apps (Spotify -> browser...) is followed.
        let res: windows::core::Result<()> = (|| {
            let sess = match m.GetCurrentSession() { Ok(s) => s, Err(_) => {
                let mut s = shared.lock().unwrap();
                if last_key.take().is_some() {
                    track_id += 1;
                    *s = Snapshot { title: "En attente".into(), track_id, ..Default::default() };
                }
                s.has_session = false; s.playing = false; s.dur = 0.0;
                return Ok(());
            }};
            let props = sess.TryGetMediaPropertiesAsync()?.get()?;
            let playing = sess.GetPlaybackInfo()?.PlaybackStatus()? == GlobalSystemMediaTransportControlsSessionPlaybackStatus::Playing;
            let (mut pos, mut dur) = (0.0, 0.0);
            if let Ok(tl) = sess.GetTimelineProperties() {
                let st = tl.StartTime()?.Duration as f64 / 1e7;
                let en = tl.EndTime()?.Duration as f64 / 1e7;
                start_s = st;
                if en - st > 0.0 {
                    dur = en - st;
                    pos = tl.Position()?.Duration as f64 / 1e7 - st;
                    if playing {
                        let upd = tl.LastUpdatedTime()?.UniversalTime;
                        pos += (filetime_now() - upd) as f64 / 1e7;
                    }
                    pos = pos.clamp(0.0, dur);
                }
            }
            let title = props.Title()?.to_string();
            let artist = props.Artist()?.to_string();
            let app = sess.SourceAppUserModelId().map(|h| h.to_string()).unwrap_or_default();
            let key = (title.clone(), artist.clone(), app);
            let changed = last_key.as_ref() != Some(&key);
            let cover = if changed { read_thumbnail(&props).ok().map(Arc::new) } else { None };
            let mut s = shared.lock().unwrap();
            if changed {
                last_key = Some(key);
                track_id += 1;
                crate::info!("Lecture : {artist} - {title}");
                s.title = title; s.artist = artist; s.cover = cover; s.track_id = track_id;
            }
            s.has_session = true; s.playing = playing; s.pos = pos; s.dur = dur; s.at = Some(Instant::now());
            Ok(())
        })();
        if let Err(e) = res {
            crate::warn!("Erreur média : {e}");
            mgr = None;
        }
    }
}

fn command(mgr: Option<&GlobalSystemMediaTransportControlsSessionManager>, cmd: Cmd, start_s: f64) {
    let sess = mgr.and_then(|m| m.GetCurrentSession().ok());
    let ok = sess.as_ref().map_or(false, |s| {
        let r = match cmd {
            Cmd::PlayPause => s.TryTogglePlayPauseAsync(),
            Cmd::Next => s.TrySkipNextAsync(),
            Cmd::Prev => s.TrySkipPreviousAsync(),
            Cmd::Seek(sec) => s.TryChangePlaybackPositionAsync(((start_s + sec) * 1e7) as i64),
        };
        r.and_then(|op| op.get()).unwrap_or(false)
    });
    if !ok {
        match cmd {
            Cmd::PlayPause => media_key(VK_MEDIA_PLAY_PAUSE),
            Cmd::Next => media_key(VK_MEDIA_NEXT_TRACK),
            Cmd::Prev => media_key(VK_MEDIA_PREV_TRACK),
            Cmd::Seek(_) => crate::info!("Cette application ne permet pas de changer la position"),
        }
    }
}

pub fn sender_pair() -> (Sender<Cmd>, Receiver<Cmd>) { std::sync::mpsc::channel() }
