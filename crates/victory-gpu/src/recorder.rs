//! Recording the game (`VICTORY_RECORD=<host>:<port>`, which
//! `scripts/linux/play.sh --record` sets, with `scripts/linux/record.py`
//! listening there): every frame shown, as the title rendered it (before
//! frame generation, without our panel and menu), copied into a buffer the
//! CPU reads, then sent as raw pixels over TCP at a steady rate
//! (`VICTORY_RECORD_FPS`, 30): the last frame again when none is new, so
//! the video keeps real time, and the sound recorded beside it stays in
//! step. The listener encodes it (NVENC under Linux; nothing is encoded in
//! the title's process).
//!
//! Each connection begins with a 64-byte line, `VICTORY-RECORD <width>
//! <height> <ffmpeg pixel format> <fps>`, space-padded; a frame of another
//! size or format ends the connection and opens another (a file of its own).

use std::io::Write;
use std::net::TcpStream;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;

/// Where the frames go, if anywhere.
fn target() -> Option<&'static str> {
    static TARGET: OnceLock<Option<String>> = OnceLock::new();
    TARGET
        .get_or_init(|| std::env::var("VICTORY_RECORD").ok().filter(|t| t.contains(':')))
        .as_deref()
}

fn fps() -> u32 {
    static FPS: OnceLock<u32> = OnceLock::new();
    *FPS.get_or_init(|| {
        std::env::var("VICTORY_RECORD_FPS").ok().and_then(|f| f.trim().parse().ok()).filter(|f| (1..=120).contains(f)).unwrap_or(30)
    })
}

/// The pixel format's name in ffmpeg's terms, for a format we send.
fn pixel_format(format: DXGI_FORMAT) -> Option<&'static str> {
    match format {
        DXGI_FORMAT_B8G8R8A8_UNORM | DXGI_FORMAT_B8G8R8A8_UNORM_SRGB | DXGI_FORMAT_B8G8R8X8_UNORM => Some("bgr0"),
        DXGI_FORMAT_R8G8B8A8_UNORM | DXGI_FORMAT_R8G8B8A8_UNORM_SRGB => Some("rgb0"),
        // Red in the low bits: ffmpeg's (msb) 2X 10B 10G 10R (lsb).
        DXGI_FORMAT_R10G10B10A2_UNORM => Some("x2bgr10le"),
        _ => None,
    }
}

/// A buffer the CPU reads, a frame copied into it, and when that copy has
/// run: the host submission it went with (0: run before the present
/// returned, the submission waited for).
struct Slot {
    buffer: ID3D12Resource,
    footprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT,
    size: u64,
    state: State,
}

#[derive(Clone, Copy, PartialEq)]
enum State {
    Free,
    /// Recorded in a present's list, not sent yet.
    Copying,
    /// Sent with this submission.
    Flying(u64),
    /// The recording thread reads it.
    Reading,
}

// SAFETY: D3D12 resources are free-threaded.
unsafe impl Send for Slot {}

const SLOTS: usize = 3;

struct Frames {
    slots: [Option<Slot>; SLOTS],
    /// When the last frame was copied: frames shown faster than the
    /// recording's rate are not all copied.
    last: Option<Instant>,
}

static FRAMES: Mutex<Frames> = Mutex::new(Frames { slots: [const { None }; SLOTS], last: None });

/// The newest frame read back: its width, height, format and rows, packed.
struct Latest {
    width: u32,
    height: u32,
    format: &'static str,
    pixels: Vec<u8>,
}

static LATEST: Mutex<Option<Latest>> = Mutex::new(None);

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Records, in a present's `list`, a copy of `texture` (in the copy-source
/// state) for the recording, if it is on and wants a frame now. The slot
/// to pass to [`recorded`] once the list is sent.
pub(crate) fn copy(device: &ID3D12Device, list: &ID3D12GraphicsCommandList, texture: &ID3D12Resource) -> Option<usize> {
    target()?;
    // SAFETY: a live texture.
    let desc = unsafe { texture.GetDesc() };
    if pixel_format(desc.Format).is_none() {
        static ONCE: AtomicBool = AtomicBool::new(false);
        if !ONCE.swap(true, Ordering::Relaxed) {
            tracing::warn!(format = desc.Format.0, "recording: frames of this format are not recorded");
        }
        return None;
    }
    let mut frames = lock(&FRAMES);
    let period = Duration::from_secs(1) / fps();
    // A little early: frames shown at the recording's rate are all taken.
    if frames.last.is_some_and(|l| l.elapsed() + Duration::from_millis(4) < period) {
        return None;
    }
    let mut footprint = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
    let mut size = 0;
    // SAFETY: a live texture's description; outputs for one subresource.
    unsafe { device.GetCopyableFootprints(&desc, 0, 1, 0, Some(&mut footprint), None, None, Some(&mut size)) };
    let index = frames.slots.iter().position(|s| s.as_ref().is_none_or(|s| s.state == State::Free))?;
    if frames.slots[index].as_ref().is_none_or(|s| s.size != size) {
        frames.slots[index] = make(device, footprint, size);
    }
    let slot = frames.slots[index].as_mut()?;
    slot.footprint = footprint;
    // SAFETY: an open list; locations naming live resources.
    unsafe {
        let to = D3D12_TEXTURE_COPY_LOCATION {
            pResource: std::mem::transmute_copy(&slot.buffer),
            Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: footprint },
        };
        let from = D3D12_TEXTURE_COPY_LOCATION {
            pResource: std::mem::transmute_copy(texture),
            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
        };
        list.CopyTextureRegion(&to, 0, 0, 0, &from, None);
    }
    slot.state = State::Copying;
    frames.last = Some(Instant::now());
    start();
    Some(index)
}

fn make(device: &ID3D12Device, footprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT, size: u64) -> Option<Slot> {
    let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_READBACK, ..Default::default() };
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: size,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        ..Default::default()
    };
    let mut buffer: Option<ID3D12Resource> = None;
    // SAFETY: plain creation.
    let made = unsafe { device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, D3D12_RESOURCE_STATE_COPY_DEST, None, &mut buffer) };
    if let Err(e) = made {
        tracing::warn!(error = %e, size, "recording: no buffer to read frames back into");
        return None;
    }
    Some(Slot { buffer: buffer?, footprint, size, state: State::Free })
}

/// The list with the copy into `slot` was sent with host submission
/// `flown` (0: it has run).
pub(crate) fn recorded(slot: Option<usize>, flown: u64) {
    let Some(index) = slot else {
        return;
    };
    if let Some(slot) = lock(&FRAMES).slots[index].as_mut() {
        slot.state = State::Flying(flown);
    }
}

fn start() {
    static STARTED: OnceLock<()> = OnceLock::new();
    STARTED.get_or_init(|| {
        let spawned = std::thread::Builder::new().name("victory recording".into()).spawn(run);
        if let Err(e) = spawned {
            tracing::warn!(error = %e, "recording: no thread");
        }
    });
}

/// Reads frames whose copies have run into [`LATEST`].
fn read_back() {
    let finished = crate::host::finished();
    let ready = {
        let mut frames = lock(&FRAMES);
        // The oldest first: the newest wins.
        let mut ready: Vec<(u64, usize, ID3D12Resource, D3D12_PLACED_SUBRESOURCE_FOOTPRINT)> = Vec::new();
        for (index, slot) in frames.slots.iter_mut().enumerate() {
            if let Some(slot) = slot
                && let State::Flying(flown) = slot.state
                && flown <= finished
            {
                slot.state = State::Reading;
                ready.push((flown, index, slot.buffer.clone(), slot.footprint));
            }
        }
        ready.sort_by_key(|r| r.0);
        ready
    };
    for (_, index, buffer, footprint) in ready {
        let f = footprint.Footprint;
        if let Some(format) = pixel_format(f.Format) {
            let row = f.Width as usize * 4;
            let mut latest = lock(&LATEST);
            let mut pixels = latest.take().map(|l| l.pixels).unwrap_or_default();
            pixels.resize(row * f.Height as usize, 0);
            let mut data = std::ptr::null_mut();
            // SAFETY: the copy has run (its submission finished); the
            // mapping spans the footprint's rows.
            unsafe {
                if buffer.Map(0, None, Some(&mut data)).is_ok() {
                    let rows = std::slice::from_raw_parts(data.cast::<u8>().add(footprint.Offset as usize), f.RowPitch as usize * f.Height as usize);
                    for (y, out) in pixels.chunks_exact_mut(row).enumerate() {
                        let at = y * f.RowPitch as usize;
                        out.copy_from_slice(&rows[at..at + row]);
                    }
                    buffer.Unmap(0, None);
                }
            }
            *latest = Some(Latest { width: f.Width, height: f.Height, format, pixels });
        }
        if let Some(slot) = lock(&FRAMES).slots[index].as_mut() {
            slot.state = State::Free;
        }
    }
}

/// A connection to the listener, for frames of one size and format.
struct Stream {
    socket: TcpStream,
    shape: (u32, u32, &'static str),
    start: Instant,
    sent: u64,
}

fn connect(target: &str, shape: (u32, u32, &'static str)) -> Option<Stream> {
    let mut socket = TcpStream::connect(target).ok()?;
    let _ = socket.set_nodelay(true);
    let mut line = format!("VICTORY-RECORD {} {} {} {}", shape.0, shape.1, shape.2, fps()).into_bytes();
    line.resize(63, b' ');
    line.push(b'\n');
    socket.write_all(&line).ok()?;
    tracing::info!(target, width = shape.0, height = shape.1, format = shape.2, fps = fps(), "recording: frames go to the listener");
    Some(Stream { socket, shape, start: Instant::now(), sent: 0 })
}

/// The recording thread: reads frames back, and sends one each period.
fn run() {
    let Some(target) = target() else {
        return;
    };
    let period = Duration::from_secs(1) / fps();
    let mut stream: Option<Stream> = None;
    let mut refused_at: Option<Instant> = None;
    let mut behind_said = false;
    loop {
        std::thread::sleep(Duration::from_millis(3));
        read_back();
        let mut latest = lock(&LATEST);
        let Some(frame) = latest.as_mut() else {
            continue;
        };
        let shape = (frame.width, frame.height, frame.format);
        if stream.as_ref().is_some_and(|s| s.shape != shape) {
            tracing::info!("recording: the frames' size or format changed; a new file");
            stream = None;
        }
        if stream.is_none() {
            if refused_at.is_some_and(|r| r.elapsed() < Duration::from_secs(2)) {
                continue;
            }
            stream = connect(target, shape);
            if stream.is_none() {
                if refused_at.is_none() {
                    tracing::warn!(target, "recording: the listener did not answer (scripts/linux/record.py); trying again every 2 s");
                }
                refused_at = Some(Instant::now());
                continue;
            }
        }
        let Some(s) = stream.as_mut() else {
            continue;
        };
        // Frames due by now, at the steady rate: the newest, again if none is new.
        let due = (s.start.elapsed().as_nanos() / period.as_nanos()) as u64 + 1;
        let behind = due.saturating_sub(s.sent);
        if behind == 0 {
            continue;
        }
        if behind > u64::from(fps()) * 2 {
            // The listener fell more than 2 s behind (the disk, the encoder): the
            // time is skipped, and the sound runs ahead of the picture from here.
            if !behind_said {
                behind_said = true;
                tracing::warn!(seconds = behind / u64::from(fps()), "recording: the listener fell behind; frames skipped (said once)");
            }
            s.sent = due - 1;
        }
        let pixels = std::mem::take(&mut frame.pixels);
        drop(latest);
        let mut written = true;
        while s.sent < due && written {
            written = s.socket.write_all(&pixels).is_ok();
            s.sent += 1;
        }
        // Back, to be sent again until a newer frame is read back (on this thread).
        if let Some(frame) = lock(&LATEST).as_mut() {
            frame.pixels = pixels;
        }
        if !written {
            tracing::warn!("recording: the listener closed the connection; the recording ends");
            return;
        }
    }
}
