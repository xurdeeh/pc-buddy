//! Read-only WinRT integration, isolated from the HTTP executor on an MTA thread.
use super::{completed, Cover, Track, MAX_ART};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::time::{Duration, Instant};
use windows::{
    core::{Interface, HSTRING},
    Foundation::TypedEventHandler,
    Graphics::Imaging::{
        BitmapAlphaMode, BitmapDecoder, BitmapEncoder, BitmapInterpolationMode, BitmapPixelFormat,
        BitmapTransform, ColorManagementMode, ExifOrientationMode,
    },
    Media::Control::{
        GlobalSystemMediaTransportControlsSession as Session,
        GlobalSystemMediaTransportControlsSessionManager as Manager,
        GlobalSystemMediaTransportControlsSessionMediaProperties as Properties,
        GlobalSystemMediaTransportControlsSessionPlaybackStatus as Status,
    },
    Storage::Streams::{
        Buffer, DataReader, IRandomAccessStream, InMemoryRandomAccessStream, InputStreamOptions,
    },
    Win32::System::WinRT::{RoInitialize, RoUninitialize, RO_INIT_MULTITHREADED},
};
const MAX_INPUT: u32 = 2 * 1024 * 1024;
const EDGE: u32 = 192;
const FULL_REFRESH: Duration = Duration::from_secs(30);
macro_rules! wait_for {
    ($until:expr,$op:expr) => {{
        if Instant::now() >= $until {
            return None;
        }
        let op = $op.ok()?;
        completed(
            $until,
            std::future::IntoFuture::into_future(op.clone()),
            || {
                let _ = op.Cancel();
            },
        )?
        .ok()?
    }};
}
struct Apartment;
impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { RoUninitialize() }
    }
}
// A hung optional thumbnail cannot stall title, artist, pause state, or track changes.
static ART_GATE: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);
#[derive(Default)]
struct ArtJob {
    started: bool,
    result: Arc<std::sync::Mutex<Option<Option<Cover>>>>,
    previous: Option<Cover>,
}
impl ArtJob {
    fn request(&mut self, work: impl FnOnce() -> Option<Cover> + Send + 'static) -> Option<Cover> {
        if !self.started {
            if let Ok(permit) = ART_GATE.try_acquire() {
                let dest = Arc::downgrade(&self.result);
                self.started = std::thread::Builder::new()
                    .name("music-cover".into())
                    .spawn(move || {
                        let _held = permit;
                        if dest.strong_count() == 0 {
                            return;
                        }
                        let value = work();
                        if let Some(d) = dest.upgrade() {
                            if let Ok(mut g) = d.lock() {
                                *g = Some(value);
                            }
                        }
                    })
                    .is_ok();
            }
        }
        self.current()
    }
    fn current(&self) -> Option<Cover> {
        self.result
            .lock()
            .ok()?
            .clone()
            .unwrap_or_else(|| self.previous.clone())
    }
    fn revalidating(prior: Option<Cover>) -> Self {
        Self {
            previous: prior,
            ..Default::default()
        }
    }
}
struct Watch {
    session: Session,
    dirty: Arc<AtomicBool>,
    token: Option<i64>,
    at: Option<Instant>,
    cached: Option<Track>,
    image: Option<(Properties, ArtJob)>,
    album: Option<(String, i32)>,
}
impl Watch {
    fn new(session: Session) -> Self {
        let dirty = Arc::new(AtomicBool::new(true));
        let flag = dirty.clone();
        let token = session
            .MediaPropertiesChanged(&TypedEventHandler::new(move |_, _| {
                flag.store(true, Ordering::Release);
                Ok(())
            }))
            .ok();
        Self {
            session,
            dirty,
            token,
            at: None,
            cached: None,
            image: None,
            album: None,
        }
    }
    fn properties(&mut self, state: &'static str, until: Instant) -> Option<Track> {
        let changed = self.dirty.swap(false, Ordering::AcqRel);
        if changed
            || self.at.is_none_or(|t| {
                t.elapsed()
                    >= if self.token.is_some() {
                        FULL_REFRESH
                    } else {
                        Duration::from_secs(6)
                    }
            })
        {
            let previous = self.cached.take();
            let prior_image = self.image.take();
            let prior_album = self.album.take();
            self.at = None;
            let p = wait_for!(until, self.session.TryGetMediaPropertiesAsync());
            let title = label(p.Title().unwrap_or_default());
            let artist = label(p.Artist().unwrap_or_default());
            if !title.is_empty() || !artist.is_empty() {
                let album = (
                    label(p.AlbumTitle().unwrap_or_default()),
                    p.TrackNumber().unwrap_or(0),
                );
                // No placeholder flash when a periodic verification re-reads the
                // same track. Never carry the previous art across an event or key change.
                let same = !changed
                    && prior_album.as_ref() == Some(&album)
                    && previous
                        .as_ref()
                        .is_some_and(|t| t.title == title && t.artist == artist);
                let prior = if same {
                    prior_image.as_ref().and_then(|(_, j)| j.current())
                } else {
                    None
                };
                self.album = Some(album);
                self.image = Some((p, ArtJob::revalidating(prior)));
                self.cached = Some(Track {
                    title,
                    artist,
                    state,
                    cover: None,
                });
            }
            // Discard the whole snapshot if a track changed during extraction.
            if self.dirty.load(Ordering::Acquire) {
                self.cached = None;
                return None;
            }
            self.at = Some(Instant::now());
        }
        let mut t = self.cached.clone()?;
        t.state = state;
        if let Some((p, image)) = &mut self.image {
            let properties = p.clone();
            t.cover = image.request(move || {
                let _apt = Service::new()?;
                cover(&properties, Instant::now() + Duration::from_secs(2))
            });
        }
        Some(t)
    }
}
impl Drop for Watch {
    fn drop(&mut self) {
        if let Some(t) = self.token {
            let _ = self.session.RemoveMediaPropertiesChanged(t);
        }
    }
}
struct Monitor {
    mgr: Manager,
    changed: Arc<AtomicBool>,
    token: Option<i64>,
}
impl Monitor {
    fn new(mgr: Manager) -> Self {
        let changed = Arc::new(AtomicBool::new(true));
        let flag = changed.clone();
        let token = mgr
            .CurrentSessionChanged(&TypedEventHandler::new(move |_, _| {
                flag.store(true, Ordering::Release);
                Ok(())
            }))
            .ok();
        Self {
            mgr,
            changed,
            token,
        }
    }
    fn same(&self, a: &Session, b: &Session) -> bool {
        // Some providers return a new session wrapper per query. In that case the
        // manager's change event separates consecutive sessions within the same app.
        a == b
            || (self.token.is_some()
                && !self.changed.load(Ordering::Acquire)
                && a.SourceAppUserModelId()
                    .ok()
                    .zip(b.SourceAppUserModelId().ok())
                    .is_some_and(|(x, y)| !x.is_empty() && x == y))
    }
}
impl Drop for Monitor {
    fn drop(&mut self) {
        if let Some(token) = self.token {
            let _ = self.mgr.RemoveCurrentSessionChanged(token);
        }
    }
}
pub(super) struct Service {
    manager: Option<Monitor>,
    watch: Option<Watch>,
    missing_since: Option<Instant>,
    _apt: Apartment,
}
impl Service {
    pub fn new() -> Option<Self> {
        // This is a newly-created worker, never the application's UI thread.
        unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.ok()?;
        Some(Self {
            manager: None,
            watch: None,
            missing_since: None,
            _apt: Apartment,
        })
    }
    pub fn sample(&mut self, until: Instant) -> Option<Track> {
        if self.manager.is_none() {
            self.manager = Some(Monitor::new(wait_for!(until, Manager::RequestAsync())));
        }
        let mgr = self.manager.as_ref()?;
        if mgr.changed.swap(false, Ordering::AcqRel) {
            self.watch = None;
        }
        let Ok(current) = mgr.mgr.GetCurrentSession() else {
            self.watch = None;
            // No current player is normal. Reacquire only occasionally to also
            // recover a broker that restarted without a session-change event.
            if self
                .missing_since
                .get_or_insert_with(Instant::now)
                .elapsed()
                >= FULL_REFRESH
            {
                self.manager = None;
                self.missing_since = None;
            }
            return None;
        };
        self.missing_since = None;
        let status = current
            .GetPlaybackInfo()
            .and_then(|v| v.PlaybackStatus())
            .ok();
        let state = match status {
            Some(Status::Playing) => "playing",
            Some(Status::Paused) => "paused",
            Some(Status::Stopped) => "stopped",
            Some(Status::Changing | Status::Closed) => {
                self.watch = None;
                return None;
            }
            _ => "unknown",
        };
        if self
            .watch
            .as_ref()
            .is_none_or(|w| !mgr.same(&w.session, &current))
        {
            self.watch = Some(Watch::new(current.clone()));
        }
        let t = self.watch.as_mut()?.properties(state, until)?;
        // A different app may have become current while its predecessor supplied art.
        (!mgr.changed.load(Ordering::Acquire)
            && mgr.same(&mgr.mgr.GetCurrentSession().ok()?, &current)
            && Instant::now() < until)
            .then_some(t)
    }
}
fn label(text: HSTRING) -> String {
    // Do not allocate an unbounded copy of a media provider's UTF-16 string.
    let s: String = char::decode_utf16(text.iter().copied().take(1024))
        .map(|r| r.unwrap_or(char::REPLACEMENT_CHARACTER))
        .filter(|c| {
            !c.is_control() && !matches!(*c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
        })
        .take(256)
        .collect();
    s.trim().to_owned()
}
fn fit(w: u32, h: u32) -> Option<(u32, u32)> {
    if w == 0 || h == 0 || w > 4096 || h > 4096 || w as u64 * h as u64 > 4_194_304 {
        return None;
    }
    let n = w.max(h).max(EDGE);
    Some(((w * EDGE / n).max(1), (h * EDGE / n).max(1)))
}
fn cover(p: &Properties, until: Instant) -> Option<Cover> {
    let s = wait_for!(until, p.Thumbnail().ok()?.OpenReadAsync());
    let stream = s.cast::<IRandomAccessStream>().ok()?;
    transcode(&stream, until)
}
// Snapshot the bounded input into RAM so the decoder never reads an open-ended
// provider stream. Allow only the built-in PNG/JPEG decoders, not generic plugins.
fn transcode(stream: &IRandomAccessStream, until: Instant) -> Option<Cover> {
    let len = u32::try_from(stream.Size().ok()?)
        .ok()
        .filter(|n| (8..=MAX_INPUT).contains(n))?;
    let buf = Buffer::Create(len).ok()?;
    let src = wait_for!(
        until,
        stream
            .GetInputStreamAt(0)
            .ok()?
            .ReadAsync(&buf, len, InputStreamOptions::None)
    );
    if src.Length().ok()? != len {
        return None;
    }
    let reader = DataReader::FromBuffer(&src).ok()?;
    let mut sig = [0; 8];
    reader.ReadBytes(&mut sig).ok()?;
    let decoder = if sig == *b"\x89PNG\r\n\x1a\n" {
        BitmapDecoder::PngDecoderId()
    } else if sig[..3] == [0xff, 0xd8, 0xff] {
        BitmapDecoder::JpegDecoderId()
    } else {
        return None;
    }
    .ok()?;
    let input = InMemoryRandomAccessStream::new().ok()?;
    if wait_for!(until, input.WriteAsync(&src)) != len {
        return None;
    }
    input.Seek(0).ok()?;
    let d = wait_for!(until, BitmapDecoder::CreateWithIdAsync(decoder, &input));
    let (w, h) = fit(d.PixelWidth().ok()?, d.PixelHeight().ok()?)?;
    let x = BitmapTransform::new().ok()?;
    x.SetScaledWidth(w).ok()?;
    x.SetScaledHeight(h).ok()?;
    x.SetInterpolationMode(BitmapInterpolationMode::Linear)
        .ok()?;
    let pixels = wait_for!(
        until,
        d.GetSoftwareBitmapTransformedAsync(
            BitmapPixelFormat::Bgra8,
            BitmapAlphaMode::Ignore,
            &x,
            ExifOrientationMode::IgnoreExifOrientation,
            ColorManagementMode::DoNotColorManage
        )
    );
    if pixels.PixelWidth().ok()? != w as i32 || pixels.PixelHeight().ok()? != h as i32 {
        return None;
    }
    // Fresh encoder removes original filenames, tagged metadata and EXIF.
    let output = InMemoryRandomAccessStream::new().ok()?;
    let e = wait_for!(
        until,
        BitmapEncoder::CreateAsync(BitmapEncoder::JpegEncoderId().ok()?, &output)
    );
    e.SetSoftwareBitmap(&pixels).ok()?;
    wait_for!(until, e.FlushAsync());
    let count = u32::try_from(output.Size().ok()?)
        .ok()
        .filter(|n| (1..=MAX_ART as u32).contains(n))?;
    let data = wait_for!(
        until,
        output.GetInputStreamAt(0).ok()?.ReadAsync(
            &Buffer::Create(count).ok()?,
            count,
            InputStreamOptions::None
        )
    );
    if data.Length().ok()? != count {
        return None;
    }
    let mut bytes = vec![0; count as usize];
    DataReader::FromBuffer(&data)
        .ok()?
        .ReadBytes(&mut bytes)
        .ok()?;
    Cover::new(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sanitize_bounds_and_dimensions() {
        assert_eq!(label(HSTRING::from("  x\u{0007}\u{202e}  ")), "x");
        assert_eq!(label(HSTRING::from("😀".repeat(900))).chars().count(), 256);
        assert!(fit(4096, 4096).is_none());
        assert!(fit(9000, 1).is_none());
        assert!(fit(1, 0).is_none());
        assert_eq!(fit(1280, 720), Some((192, 108)));
    }
    #[test]
    fn slow_art_is_optional_and_late_completion_cannot_replace_a_new_track() {
        let (unblock, wait) = std::sync::mpsc::channel();
        let (entered, started) = std::sync::mpsc::channel();
        let mut old = ArtJob::default();
        let previous = Arc::downgrade(&old.result);
        assert!(old
            .request(move || {
                let _ = entered.send(());
                let _ = wait.recv_timeout(Duration::from_secs(2));
                Cover::new(vec![1])
            })
            .is_none());
        started.recv_timeout(Duration::from_secs(2)).unwrap();
        let mut playing = (*super::super::fixture()).clone();
        playing.cover = None;
        assert_eq!(playing.status()["state"], "playing");
        assert!(playing.status()["artwork_id"].is_null());
        drop(old);
        let mut next = ArtJob::default();
        assert!(next.request(|| Cover::new(vec![2])).is_none());
        unblock.send(()).unwrap();
        let end = Instant::now() + Duration::from_secs(1);
        let cover = loop {
            if let Some(c) = next.request(|| Cover::new(vec![2])) {
                break c;
            }
            assert!(Instant::now() < end);
            std::thread::sleep(Duration::from_millis(5));
        };
        assert_eq!(&*cover.data, &[2]);
        assert!(previous.upgrade().is_none());
    }
    #[test]
    #[ignore = "explicit read-only current-user GSMTC compatibility check"]
    fn native_session_observational_smoke() {
        // Print availability only; never output track text, source IDs or artwork.
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut s = Service::new().expect("WinRT MTA");
            let mut n = 0;
            let mut has_art = false;
            let mut has_session = false;
            for _ in 0..3 {
                let t = s.sample(Instant::now() + Duration::from_secs(2));
                has_session |= s
                    .manager
                    .as_ref()
                    .is_some_and(|m| m.mgr.GetCurrentSession().is_ok());
                if let Some(t) = t {
                    n += 1;
                    has_art |= t
                        .cover
                        .as_ref()
                        .is_some_and(|c| !c.data.is_empty() && c.data.len() <= MAX_ART);
                }
                std::thread::sleep(Duration::from_millis(450));
            }
            tx.send((s.manager.is_some(), has_session, n, has_art)).ok();
        });
        let (mgr, session, count, art) = rx
            .recv_timeout(Duration::from_secs(9))
            .expect("bounded GSMTC probe");
        eprintln!("GSMTC manager_retained={mgr}, current_session={session}, metadata_samples={count}/3, valid_artwork={art}");
    }
    #[test]
    fn verifying_unchanged_cover_preserves_digest_until_a_definitive_result() {
        let c = Cover::new(vec![1]).unwrap();
        let key = c.id.clone();
        let same = ArtJob::revalidating(Some(c));
        assert_eq!(same.current().unwrap().id, key);
        *same.result.lock().unwrap() = Some(None);
        assert!(same.current().is_none());
        let next = ArtJob::revalidating(None);
        assert!(next.current().is_none());
    }
    fn fixture_stream(bytes: &[u8]) -> Option<IRandomAccessStream> {
        use windows::Storage::Streams::DataWriter;
        let s = InMemoryRandomAccessStream::new().ok()?;
        let w = DataWriter::new().ok()?;
        w.WriteBytes(bytes).ok()?;
        let b = w.DetachBuffer().ok()?;
        let until = Instant::now() + Duration::from_secs(3);
        wait_for!(until, s.WriteAsync(&b));
        s.Seek(0).ok()?;
        s.cast().ok()
    }
    #[test]
    fn native_transcode_uses_real_windows_decoder_and_rejects_other_formats() {
        std::thread::spawn(|| {
            let _apt = Service::new().unwrap();
            let input = fixture_stream(include_bytes!("../../assets/qa-media.png")).unwrap();
            let t = transcode(&input, Instant::now() + Duration::from_secs(4))
                .expect("native PNG -> JPEG");
            assert!(t.data.starts_with(&[0xff, 0xd8, 0xff]));
            assert!(t.data.len() < MAX_ART);
            let invalid = fixture_stream(b"unsupported-format").unwrap();
            assert!(transcode(&invalid, Instant::now() + Duration::from_secs(1)).is_none());
        })
        .join()
        .unwrap()
    }
}
