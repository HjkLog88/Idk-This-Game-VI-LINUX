//! The run's numbers on the picture, in every build (`VICTORY_PANEL=1`; off
//! by default; F3 or the settings menu shows and hides it while our window
//! has the focus; the time spent recording is counted in diagnostics builds
//! only): white
//! text on a black box in the upper left corner of what is shown, so that a
//! screenshot carries them, with what it costs itself on the submitting
//! thread, and under the text a graph of the last frames' times against the
//! frame time asked for. Made again twice a second from the counters of
//! the frame-rate line, memory and textures; a frame itself only copies the
//! box out of a buffer in the card's memory. Copied onto the swap chain's
//! buffer, behind the title's picture: saved frames and the frame recorder
//! see the title's own.

use std::collections::VecDeque;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_F3};
use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};

use super::font::{colour, colours, glyph};
use super::{Host, HostList, transition};

/// How far down the panel and the start's notice are, in dots.
const TOP: u32 = 24;

/// How often the numbers change.
const EVERY: Duration = Duration::from_millis(500);

/// A character's dots, and with the space beside and below it.
const GLYPH: (u32, u32) = (5, 7);
const CELL: (u32, u32) = (6, 9);
/// Characters in a line, lines, and the box's rim in dots.
const COLUMNS: u32 = 40;
const LINES: u32 = 12;
const RIM: u32 = 3;
/// Lines' height of the frame time graph under the text.
const GRAPH_LINES: u32 = 4;
/// Frames the graph shows, a dot wide each, and the frame time numbers look
/// back over.
const HISTORY: usize = (COLUMNS * CELL.0) as usize;

/// The colours a box is painted in: its ground, the text, and the graph's
/// frames on time, late and hitches, and its line at the frame time asked for.
const BACK: usize = 0;
const TEXT: usize = 1;
const ON_TIME: usize = 2;
const LATE: usize = 3;
const HITCH: usize = 4;
const AIM: usize = 5;
const PALETTE: [[u8; 3]; 6] = [[0, 0, 0], [0xFF, 0xFF, 0xFF], [0x3C, 0xD2, 0x5A], [0xF0, 0xC8, 0x28], [0xF0, 0x3C, 0x3C], [0xD0, 0xD0, 0xD0]];

/// A frame up to this much longer than the frame time asked for (or, with
/// none asked, the median) is on time; up to [`HITCH_OVER`], late; past it, a
/// hitch.
const LATE_OVER: f64 = 1.15;
const HITCH_OVER: f64 = 1.5;

/// The texts are put into one of these in turn: the card reads the others,
/// at most half a second old.
const UPLOADS: usize = 4;

fn asked() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| crate::switch::on("VICTORY_PANEL"))
}

/// Whether it is shown now.
pub(super) fn shown() -> &'static AtomicBool {
    static SHOWN: OnceLock<AtomicBool> = OnceLock::new();
    SHOWN.get_or_init(|| AtomicBool::new(asked()))
}

/// F3 was pressed since the last call, with one of our windows in front.
fn pressed() -> bool {
    static DOWN: AtomicBool = AtomicBool::new(false);
    // SAFETY: a plain query.
    let down = unsafe { GetAsyncKeyState(i32::from(VK_F3)) } < 0;
    if DOWN.swap(down, Ordering::Relaxed) || !down {
        return false;
    }
    let mut process = 0;
    // SAFETY: plain queries; room for the answer.
    unsafe { GetWindowThreadProcessId(GetForegroundWindow(), &mut process) };
    process == std::process::id()
}

/// A box's characters in a line, and lines.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) struct Shape {
    columns: u32,
    lines: u32,
}

/// The numbers panel's box: the text, and the graph under it.
const PANEL: Shape = Shape { columns: COLUMNS, lines: LINES + GRAPH_LINES };

/// The box's size in pixels, a dot being `scale` of them each way.
const fn size(shape: Shape, scale: u32) -> (u32, u32) {
    ((shape.columns * CELL.0 + 2 * RIM) * scale, (shape.lines * CELL.1 + 2 * RIM) * scale)
}

/// Pixels to a dot for a picture that high: a 720-line screenshot of it
/// shows one and a third.
fn scale(height: u32) -> u32 {
    (height / 540).max(1)
}

/// Whether a dot of the picture of `lines` is white.
fn lit(lines: &[String], shape: Shape, x: u32, y: u32) -> bool {
    let (Some(x), Some(y)) = (x.checked_sub(RIM), y.checked_sub(RIM)) else {
        return false;
    };
    if x % CELL.0 >= GLYPH.0 || y % CELL.1 >= GLYPH.1 || x / CELL.0 >= shape.columns {
        return false;
    }
    let Some(&c) = lines.get((y / CELL.1) as usize).and_then(|l| l.as_bytes().get((x / CELL.0) as usize)) else {
        return false;
    };
    (glyph(c.to_ascii_uppercase())[(y % CELL.1) as usize] >> (GLYPH.0 - 1 - x % CELL.0)) & 1 != 0
}

/// What a box shows: lines of text, and the panel's graph under them.
#[derive(Clone, Default)]
struct Picture {
    lines: Vec<String>,
    graph: Option<Graph>,
}

/// The frame time graph: a bar a frame, the newest on the right, each its
/// height in dots and its colour; and the line at the frame time asked for,
/// in dots from the bottom.
#[derive(Clone, Default, PartialEq, Debug)]
struct Graph {
    bars: Vec<(u32, usize)>,
    aim: Option<u32>,
}

/// The graph's height in dots (a dot of room above it and below).
const GRAPH_DOTS: u32 = GRAPH_LINES * CELL.1 - 2;

/// The colour of a dot of `picture`.
fn dot(picture: &Picture, shape: Shape, x: u32, y: u32) -> usize {
    if lit(&picture.lines, shape, x, y) {
        return TEXT;
    }
    let Some(graph) = &picture.graph else { return BACK };
    let top = RIM + (shape.lines - GRAPH_LINES) * CELL.1 + 1;
    let (Some(x), Some(row)) = (x.checked_sub(RIM), y.checked_sub(top)) else { return BACK };
    if row >= GRAPH_DOTS || x >= shape.columns * CELL.0 {
        return BACK;
    }
    // Dots from the bottom, the bottom row 0.
    let up = GRAPH_DOTS - 1 - row;
    let start = (shape.columns * CELL.0) as usize - graph.bars.len().min((shape.columns * CELL.0) as usize);
    let bar = (x as usize).checked_sub(start).and_then(|i| graph.bars.get(i));
    if graph.aim == Some(up) && x % 2 == 0 {
        return AIM;
    }
    match bar {
        Some(&(height, colour)) if up < height => colour,
        _ => BACK,
    }
}

/// The colour of a frame of `ms` against `reference`, the frame time asked for or the median.
fn judged(ms: f64, reference: f64) -> usize {
    if ms <= reference * LATE_OVER {
        ON_TIME
    } else if ms <= reference * HITCH_OVER {
        LATE
    } else {
        HITCH
    }
}

/// The box as rows of `pitch` bytes, in `palette`'s colours.
fn painted(picture: &Picture, shape: Shape, scale: u32, palette: &[Vec<u8>], pitch: usize) -> Vec<u8> {
    let (width, height) = size(shape, scale);
    let bytes = palette[BACK].len();
    let mut out = vec![0; pitch * height as usize];
    for y in 0..height / scale {
        let top = pitch * (y * scale) as usize;
        for x in 0..width / scale {
            let colour = &palette[dot(picture, shape, x, y)];
            for i in 0..scale {
                let at = top + (x * scale + i) as usize * bytes;
                out[at..at + bytes].copy_from_slice(colour);
            }
        }
        for i in 1..scale as usize {
            out.copy_within(top..top + pitch, top + i * pitch);
        }
    }
    out
}

/// The counters read for it. They grow, and go back to 0 with the frame-rate
/// line (right behind a look of ours).
#[derive(Clone, Copy, Default)]
struct Counters([u64; COUNTERS]);

const COUNTERS: usize = 11;

impl Counters {
    fn now() -> Counters {
        use super::{CARD_CLOCK_US, COPY_BACK, PREPARING};
        #[cfg(feature = "diagnostics")]
        let recording = crate::copystat::peek(crate::copystat::C::RecordNs);
        #[cfg(not(feature = "diagnostics"))]
        let recording = 0;
        let get = |a: &std::sync::atomic::AtomicU64| a.load(Ordering::Relaxed);
        Counters([
            super::worked(),
            get(&CARD_CLOCK_US[0]),
            get(&CARD_CLOCK_US[1]),
            get(&CARD_CLOCK_US[2]),
            get(&PREPARING[3]),
            get(&COPY_BACK[0]),
            get(&COPY_BACK[1]),
            get(&crate::shadow::CARD_STATS[0]),
            crate::draw::dropped_now(),
            recording,
            crate::draw::drawn(),
        ])
    }

    /// What came since `before`, per frame.
    fn since(self, before: Counters, frames: f64) -> [f64; COUNTERS] {
        let mut out = [0.0; COUNTERS];
        for (i, out) in out.iter_mut().enumerate() {
            let (was, is) = (before.0[i], self.0[i]);
            *out = if is >= was { is - was } else { is } as f64 / frames;
        }
        out
    }
}

/// The process's memory in bytes: in physical memory, and committed
/// (private bytes).
fn process_memory() -> (u64, u64) {
    use windows_sys::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    let mut c = PROCESS_MEMORY_COUNTERS {
        cb: size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
        ..Default::default()
    };
    // SAFETY: our own process and a sized structure.
    unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut c, c.cb) };
    (c.WorkingSetSize as u64, c.PagefileUsage as u64)
}

/// The first line: the frames rendered a second and, with frame generation,
/// those shown (`per` for each one rendered).
fn generated(fps: f64, per: u32) -> String {
    match per {
        0 | 1 => format!("FPS {fps:.1}  FRAME GEN OFF"),
        per => format!("FPS {fps:.1}  SHOWN {:.1}  FRAME GEN {per}X", fps * f64::from(per)),
    }
}

/// The frame time the frame clock asks for, in milliseconds: with frame
/// generation showing frames that of the frames rendered
/// (`VICTORY_FRAMEGEN_INTERVAL_US`), else `VICTORY_FRAME_INTERVAL_US`; none
/// when there is no cap (1 ms or less).
fn aim_ms(per: u32) -> Option<f64> {
    let read = |name: &str| std::env::var(name).ok().and_then(|v| v.trim().parse::<f64>().ok());
    let us = if per > 1 { read("VICTORY_FRAMEGEN_INTERVAL_US").or_else(|| read("VICTORY_FRAME_INTERVAL_US")) } else { read("VICTORY_FRAME_INTERVAL_US") };
    us.map(|us| us / 1e3).filter(|&ms| ms > 1.0)
}

/// What the last frames' times say ([`HISTORY`] of them, in milliseconds).
#[derive(Clone, Copy, Default, PartialEq, Debug)]
struct Pacing {
    /// The 99th percentile and the longest.
    p99: f64,
    longest: f64,
    median: f64,
    /// How far a frame's time is from the one before, on average: 0 for an
    /// even pace.
    jitter: f64,
    /// Frames past [`HITCH_OVER`] of the frame time asked for (or the median).
    hitches: usize,
    /// The seconds they cover.
    seconds: f64,
}

fn pacing(times: &VecDeque<f32>, aim: Option<f64>) -> Pacing {
    if times.is_empty() {
        return Pacing::default();
    }
    let mut sorted: Vec<f64> = times.iter().map(|&t| f64::from(t)).collect();
    sorted.sort_by(f64::total_cmp);
    let at = |q: f64| sorted[((sorted.len() - 1) as f64 * q).round() as usize];
    let median = at(0.5);
    let reference = aim.unwrap_or(median);
    let steps: f64 = times.iter().zip(times.iter().skip(1)).map(|(a, b)| f64::from((b - a).abs())).sum();
    Pacing {
        p99: at(0.99),
        longest: sorted[sorted.len() - 1],
        median,
        jitter: steps / (times.len().max(2) - 1) as f64,
        hitches: times.iter().filter(|&&t| judged(f64::from(t), reference) == HITCH).count(),
        seconds: sorted.iter().sum::<f64>() / 1e3,
    }
}

/// The graph of `times`: bars up to twice the frame time asked for (or the
/// median), the line at that time halfway up.
fn graph(times: &VecDeque<f32>, aim: Option<f64>, median: f64) -> Graph {
    let reference = aim.unwrap_or(median).max(1.0);
    let full = 2.0 * reference;
    let bars = times
        .iter()
        .map(|&t| {
            let ms = f64::from(t);
            let height = ((ms / full) * f64::from(GRAPH_DOTS)).ceil().clamp(1.0, f64::from(GRAPH_DOTS)) as u32;
            (height, judged(ms, reference))
        })
        .collect();
    Graph { bars, aim: aim.map(|_| GRAPH_DOTS / 2) }
}

/// The text. `c`: [`Counters`] per frame, `ms` a frame's time, `p` the last
/// frames' pace against `aim`, `cost` what this takes of a frame, in
/// microseconds.
fn text(c: &[f64; COUNTERS], ms: f64, p: &Pacing, aim: Option<f64>, cost: f64, host: &Host) -> Vec<String> {
    let gb = |bytes: u64| bytes as f64 / (1u64 << 30) as f64;
    let (working, private) = process_memory();
    let [budget, used, _, shared] = host.video_memory().unwrap_or_default();
    let idle = (c[1] / 1e3).min(ms);
    let fps = 1e3 / ms.max(0.001);
    vec![
        generated(fps, crate::streamline::shown_per_frame()),
        format!("FRAME {ms:.1} MS  P99 {:.1}  MAX {:.0}", p.p99, p.longest),
        format!("1% LOW {:.1}  JITTER {:.1} MS  HITCHES {}", 1e3 / p.p99.max(0.001), p.jitter, p.hitches),
        format!("DRAWS {:.0}  DROPPED {:.0}", c[10], c[8]),
        format!("SUBMIT BUSY {:.1}  WAITS FOR GPU {:.1}", c[0] / 1e3, c[3] / 1e3),
        format!("GPU BUSY {:.1}  IDLE BEHIND US {:.1}", ms - idle, c[2] / 1e3),
        if cfg!(feature = "diagnostics") {
            format!("RECORDING {:.0} MS  COPY BACK {:.1}", c[9] / 1e6, c[5] / 1e3)
        } else {
            format!("COPY BACK {:.1} MS", c[5] / 1e3)
        },
        format!("MB UP {:.0}  TEXTURES {:.0}  BACK {:.0}", c[7] / 1e6, c[4] / 1e6, c[6] / 1e6),
        format!("RAM {:.1} GB  IN MEMORY {:.1}", gb(private), gb(working)),
        format!("VRAM {:.1}/{:.1} GB  SHARED {:.1}", gb(used), gb(budget), gb(shared)),
        format!("THIS PANEL {:.0} US A FRAME", cost),
        match aim {
            Some(aim) => format!("LAST {:.0} S  LINE AT {aim:.1} MS", p.seconds),
            None => format!("LAST {:.0} S  NO CAP: AGAINST MEDIAN", p.seconds),
        },
    ]
}

/// [`PALETTE`] in a swap chain's format.
fn palette(format: DXGI_FORMAT) -> Option<Vec<Vec<u8>>> {
    PALETTE.iter().map(|&rgb| colour(format, rgb)).collect()
}

/// The buffers of a box that size and format.
struct Buffers {
    shape: Shape,
    format: DXGI_FORMAT,
    scale: u32,
    pitch: u32,
    uploads: Vec<(ID3D12Resource, *mut u8)>,
    card: ID3D12Resource,
    /// The upload written last.
    turn: usize,
    /// It is not in the card's buffer yet.
    fresh: bool,
}

// SAFETY: free-threaded resources, and memory only written under the presenter's lock.
unsafe impl Send for Buffers {}

impl Buffers {
    fn new(host: &Host, shape: Shape, format: DXGI_FORMAT, scale: u32) -> Option<Buffers> {
        let (width, height) = size(shape, scale);
        let pitch = (width * colours(format)?[0].len() as u32).next_multiple_of(256);
        let bytes = u64::from(pitch) * u64::from(height);
        let uploads = (0..UPLOADS).map(|_| host.upload_buffer(bytes)).collect::<Option<Vec<_>>>()?;
        let heap = D3D12_HEAP_PROPERTIES {
            Type: D3D12_HEAP_TYPE_DEFAULT,
            ..Default::default()
        };
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Width: bytes,
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            ..Default::default()
        };
        let mut card: Option<ID3D12Resource> = None;
        // SAFETY: plain creation of a buffer.
        unsafe {
            host.device
                .CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, D3D12_RESOURCE_STATE_COMMON, None, &mut card)
                .ok()?;
        }
        Some(Buffers { shape, format, scale, pitch, uploads, card: card?, turn: 0, fresh: false })
    }

    fn write(&mut self, picture: &Picture) {
        let Some(palette) = palette(self.format) else { return };
        let picture = painted(picture, self.shape, self.scale, &palette, self.pitch as usize);
        self.turn = (self.turn + 1) % UPLOADS;
        // SAFETY: a mapped upload buffer of the picture's size, which the card read a second or more ago.
        unsafe { std::ptr::copy_nonoverlapping(picture.as_ptr(), self.uploads[self.turn].1, picture.len()) };
        self.fresh = true;
    }

    /// Records the copy of the box onto `back` (of `width` x `height`, in the
    /// state to be copied into), its upper left corner at `at`.
    fn copy(&mut self, list: &ID3D12GraphicsCommandList, back: &ID3D12Resource, at: (u32, u32), (width, height): (u32, u32)) {
        let (w, h) = size(self.shape, self.scale);
        if at.0 >= width || at.1 >= height {
            return;
        }
        // SAFETY: an open list and live resources; the box lies within both.
        unsafe {
            if std::mem::take(&mut self.fresh) {
                list.CopyResource(&self.card, &self.uploads[self.turn].0);
                list.ResourceBarrier(&[transition(&self.card, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_COPY_SOURCE)]);
            }
            let from = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(&self.card),
                Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                    PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                        Offset: 0,
                        Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                            Format: self.format,
                            Width: w,
                            Height: h,
                            Depth: 1,
                            RowPitch: self.pitch,
                        },
                    },
                },
            };
            let to = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(back),
                Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
            };
            let part = D3D12_BOX { left: 0, top: 0, front: 0, right: w.min(width - at.0), bottom: h.min(height - at.1), back: 1 };
            list.CopyTextureRegion(&to, at.0, at.1, 0, &from, Some(&part));
        }
    }
}

/// The panel of a presenter.
pub(super) struct Panel {
    since: Instant,
    frames: u32,
    last: Instant,
    /// The last frames' times in milliseconds, the oldest first.
    times: VecDeque<f32>,
    /// What this took since the last text.
    cost: Duration,
    before: Counters,
    picture: Picture,
    changed: bool,
    buffers: Option<Buffers>,
    failed: bool,
}

impl Panel {
    pub(super) fn new() -> Panel {
        let now = Instant::now();
        Panel {
            since: now,
            frames: 0,
            last: now,
            times: VecDeque::with_capacity(HISTORY),
            cost: Duration::ZERO,
            before: Counters::default(),
            picture: Picture::default(),
            changed: false,
            buffers: None,
            failed: false,
        }
    }

    /// A frame was presented; `line`: the counters go back to 0 right behind
    /// this call. (Not shown it asks for the key's state and no more.)
    pub(super) fn frame(&mut self, line: bool) {
        if pressed() {
            shown().fetch_xor(true, Ordering::Relaxed);
        }
        if !shown().load(Ordering::Relaxed) {
            self.frames = 0;
            return;
        }
        let now = Instant::now();
        if self.frames == 0 && now - self.last > 2 * EVERY {
            // (Shown from here on.)
            (self.since, self.last, self.before) = (now, now, Counters::now());
            self.times.clear();
            self.frames = 0;
        } else {
            if self.times.len() == HISTORY {
                self.times.pop_front();
            }
            self.times.push_back(((now - self.last).as_secs_f64() * 1e3) as f32);
        }
        self.frames += 1;
        self.last = now;
        let elapsed = now - self.since;
        if elapsed < EVERY && !(line && elapsed * 2 >= EVERY) {
            return;
        }
        let Some(host) = super::host() else { return };
        let frames = f64::from(self.frames);
        let counters = Counters::now();
        let c = counters.since(self.before, frames);
        self.before = counters;
        let cost = self.cost.as_secs_f64() * 1e6 / frames;
        let aim = aim_ms(crate::streamline::shown_per_frame());
        let p = pacing(&self.times, aim);
        self.picture = Picture {
            lines: text(&c, elapsed.as_secs_f64() * 1e3 / frames, &p, aim, cost, host),
            graph: Some(graph(&self.times, aim, p.median)),
        };
        self.changed = true;
        (self.since, self.frames) = (now, 0);
        self.cost = now.elapsed();
    }

    /// Records the copy of the box onto `back`, a buffer of the swap chain of
    /// that size and format in the state to be copied into.
    pub(super) fn draw(
        &mut self,
        host: &Host,
        list: &HostList,
        back: &ID3D12Resource,
        (width, height): (u32, u32),
        format: DXGI_FORMAT,
    ) {
        if !shown().load(Ordering::Relaxed) || self.picture.lines.is_empty() || self.failed {
            return;
        }
        let began = Instant::now();
        // Not the title's: the frame recorder leaves it out.
        #[cfg(feature = "diagnostics")]
        let _ours = crate::replay::record::unrecorded();
        let scale = scale(height);
        if self.buffers.as_ref().is_none_or(|b| (b.format, b.scale) != (format, scale)) {
            // (What the card may still read stays: a picture's size changes once or twice in a run.)
            std::mem::forget(self.buffers.take());
            self.buffers = Buffers::new(host, PANEL, format, scale);
            self.failed = self.buffers.is_none();
            self.changed = true;
        }
        let Some(buffers) = &mut self.buffers else { return };
        if std::mem::take(&mut self.changed) {
            buffers.write(&self.picture);
        }
        // As far down as the start's notice: a bar of the desktop over a window's top edge leaves the first line.
        buffers.copy(&list.list, back, (0, TOP * scale), (width, height));
        self.cost += began.elapsed();
    }
}

/// How long the start's notice stays.
const NOTICE_FOR: Duration = Duration::from_secs(30);
/// The longest notice line, in characters.
const NOTICE_COLUMNS: u32 = 52;

/// What this card does for frame generation, said at the top of the picture
/// for the first [`NOTICE_FOR`] of a run (`crate::streamline::notice`); in
/// every build, nothing without a notice.
pub(super) struct Notice {
    lines: Vec<String>,
    shape: Shape,
    since: Option<Instant>,
    buffers: Option<Buffers>,
    written: bool,
    done: bool,
}

impl Notice {
    pub(super) fn new() -> Notice {
        // The first start of a new victory.exe says first that it restarts by itself (menu.rs).
        let warmup = super::menu::warmup_seconds().map(super::menu::warmup_notice).unwrap_or_default();
        let lines: Vec<String> =
            warmup.into_iter().chain(crate::streamline::notice()).map(|l| l.to_ascii_uppercase()).collect();
        let columns = lines.iter().map(|l| l.len() as u32).max().unwrap_or(0).min(NOTICE_COLUMNS);
        let shape = Shape { columns, lines: lines.len() as u32 };
        Notice { done: lines.is_empty(), lines, shape, since: None, buffers: None, written: false }
    }

    /// Records the copy of the notice onto `back` (as [`Panel::draw`]), at
    /// the top in the middle, while it is due.
    pub(super) fn draw(&mut self, host: &Host, list: &HostList, back: &ID3D12Resource, (width, height): (u32, u32), format: DXGI_FORMAT) {
        if self.done {
            return;
        }
        let since = *self.since.get_or_insert_with(Instant::now);
        if since.elapsed() > NOTICE_FOR {
            // (Its buffers stay: the card may still read them.)
            std::mem::forget(self.buffers.take());
            self.done = true;
            return;
        }
        #[cfg(feature = "diagnostics")]
        let _ours = crate::replay::record::unrecorded();
        let scale = scale(height);
        if self.buffers.as_ref().is_none_or(|b| (b.format, b.scale) != (format, scale)) {
            std::mem::forget(self.buffers.take());
            self.buffers = Buffers::new(host, self.shape, format, scale);
            self.written = false;
            if self.buffers.is_none() {
                self.done = true;
                return;
            }
        }
        let Some(buffers) = &mut self.buffers else { return };
        if !std::mem::replace(&mut self.written, true) {
            buffers.write(&Picture { lines: self.lines.clone(), graph: None });
        }
        let (w, _) = size(self.shape, scale);
        let at = (width.saturating_sub(w) / 2, TOP * scale);
        buffers.copy(&list.list, back, at, (width, height));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every character the lines use has its own picture, and no two look
    /// alike.
    #[test]
    fn characters_differ() {
        let used: Vec<u8> = (b'0'..=b'9').chain(b'A'..=b'Z').chain(*b"./-:% ").collect();
        for (i, a) in used.iter().enumerate() {
            assert_ne!(glyph(*a), glyph(b'#'), "{} has a picture", *a as char);
            assert!(glyph(*a).iter().all(|row| row >> GLYPH.0 == 0));
            for b in &used[i + 1..] {
                assert_ne!(glyph(*a), glyph(*b), "{} {}", *a as char, *b as char);
            }
        }
    }

    /// The frame generation line fits the box and says what is shown.
    #[test]
    fn generated_frames_are_told() {
        assert_eq!(generated(27.5, 1), "FPS 27.5  FRAME GEN OFF");
        assert_eq!(generated(15.0, 2), "FPS 15.0  SHOWN 30.0  FRAME GEN 2X");
        assert!(generated(999.9, 6).len() <= COLUMNS as usize);
    }

    /// Even frames have no jitter and no hitch; one long frame is a hitch and
    /// the longest, and moves the pace twice.
    #[test]
    fn the_pace_of_the_last_frames() {
        let even: VecDeque<f32> = std::iter::repeat_n(66.7, 100).collect();
        let p = pacing(&even, Some(66.7));
        assert_eq!((p.hitches, p.jitter), (0, 0.0));
        assert!((p.median - 66.7).abs() < 1e-3 && (p.seconds - 6.67).abs() < 1e-2);
        let mut one: VecDeque<f32> = even.clone();
        one[50] = 120.0;
        let p = pacing(&one, Some(66.7));
        assert_eq!(p.hitches, 1);
        // One frame in a hundred is past the 99th percentile.
        assert!((p.longest - 120.0).abs() < 1e-3 && (p.p99 - 66.7).abs() < 1e-3);
        assert!((p.jitter - 2.0 * 53.3 / 99.0).abs() < 1e-2, "{}", p.jitter);
        // With no cap the median is the reference: 50 ms against 33 is a hitch.
        let mut free: VecDeque<f32> = std::iter::repeat_n(33.3, 10).collect();
        free.push_back(50.0);
        assert_eq!(pacing(&free, None).hitches, 1);
        assert_eq!(pacing(&VecDeque::new(), None), Pacing::default());
    }

    /// Bars stand on the bottom, up to twice the frame time asked for, in the
    /// colour of their lateness; the line is halfway up.
    #[test]
    fn the_graph_shows_each_frame() {
        let times: VecDeque<f32> = [66.7, 80.0, 140.0, 500.0].into_iter().collect();
        let g = graph(&times, Some(66.7), 70.0);
        assert_eq!(g.aim, Some(GRAPH_DOTS / 2));
        assert_eq!(g.bars.iter().map(|b| b.1).collect::<Vec<_>>(), [ON_TIME, LATE, HITCH, HITCH]);
        assert_eq!(g.bars[0].0, GRAPH_DOTS / 2);
        assert_eq!(g.bars[3].0, GRAPH_DOTS);
        let picture = Picture { lines: Vec::new(), graph: Some(g) };
        let bottom = RIM + PANEL.lines * CELL.1 - 2;
        let right = RIM + COLUMNS * CELL.0 - 1;
        // The newest frame, a hitch, on the right from the bottom row up; the one before it.
        assert_eq!(dot(&picture, PANEL, right, bottom), HITCH);
        assert_eq!(dot(&picture, PANEL, right - 3, bottom), ON_TIME);
        // Left of the oldest frame there are no bars, only the line, every other dot.
        let line = bottom - GRAPH_DOTS / 2;
        assert_eq!(dot(&picture, PANEL, RIM, line), AIM);
        assert_eq!(dot(&picture, PANEL, RIM + 1, line), BACK);
        assert_eq!(dot(&picture, PANEL, RIM + 1, bottom), BACK);
        // Not under the box's rim.
        assert_eq!(dot(&picture, PANEL, right, bottom + 2), BACK);
    }

    /// The palette's black and white are the bytes the text has always been painted with.
    #[test]
    fn colours_in_every_format() {
        for format in [DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_R10G10B10A2_UNORM, DXGI_FORMAT_R16G16B16A16_FLOAT] {
            let palette = palette(format).unwrap();
            let known = colours(format).unwrap();
            assert_eq!((palette[BACK].as_slice(), palette[TEXT].as_slice()), (known[0], known[1]));
            assert!(palette.iter().all(|c| c.len() == known[0].len()));
        }
        assert_eq!(colour(DXGI_FORMAT_B8G8R8A8_UNORM, [1, 2, 3]).unwrap(), [3, 2, 1, 0xFF]);
        assert!(palette(DXGI_FORMAT_R32G32B32A32_FLOAT).is_none());
    }

    #[test]
    fn a_box_is_painted() {
        let lines = Picture { lines: vec!["I".to_owned(), " i".to_owned()], graph: None };
        for scale in [1, 2, 4] {
            let (width, height) = size(PANEL, scale);
            let pitch = (width * 4).next_multiple_of(256) as usize;
            let palette = palette(DXGI_FORMAT_R10G10B10A2_UNORM).unwrap();
            let colours = [palette[BACK].as_slice(), palette[TEXT].as_slice()];
            let picture = painted(&lines, PANEL, scale, &palette, pitch);
            assert_eq!(picture.len(), pitch * height as usize);
            let at = |x: u32, y: u32| &picture[y as usize * pitch + x as usize * 4..][..4];
            // The rim is black, the first letter's top row lit in its middle.
            assert_eq!(at(0, 0), colours[0]);
            assert_eq!(at((RIM + 2) * scale, RIM * scale), colours[1]);
            assert_eq!(at((RIM + 2) * scale + scale - 1, RIM * scale + scale - 1), colours[1]);
            assert_eq!(at(RIM * scale, RIM * scale), colours[0]);
            // Small letters are shown as capitals, a line and a cell on.
            assert_eq!(at((RIM + CELL.0 + 2) * scale, (RIM + CELL.1) * scale), colours[1]);
            // Nothing past a line's end.
            assert_eq!(at((RIM + CELL.0 * 2 + 2) * scale, (RIM + CELL.1) * scale), colours[0]);
        }
    }

    #[test]
    fn counters_that_went_back_to_nothing_count_from_there() {
        let (mut a, mut b) = (Counters::default(), Counters::default());
        (a.0[0], b.0[0]) = (10, 30);
        (a.0[1], b.0[1]) = (50, 20);
        let c = b.since(a, 10.0);
        assert_eq!((c[0], c[1]), (2.0, 2.0));
    }
}
