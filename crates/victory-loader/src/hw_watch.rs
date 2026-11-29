//! Who writes a word: `VICTORY_HW_WATCH=<address>[:<len>[:rw]][,...]` (hex,
//! up to four, `len` 1, 2, 4 or 8, aligned to it; `rw`: reads too) arms the CPU's debug
//! registers on every thread of the process for writes there, and keeps
//! the last writes (thread, code, value after) for the crash report and the
//! log. A write by the kernel (a file read into the page, a view mapped
//! over it) is not seen; one by any code of the process is, ours too.
//!
//! Why: the title crashed twice on a word it had just written reading 0
//! (`0x743642bd8`, the same address each run, frame ~8550); what wrote the
//! 0 was not in the dumps.
//!
//! Under Wine the registers of another thread are set by the server, which
//! stops the thread and writes them with ptrace; a hit reaches the
//! vectored handlers as `EXCEPTION_SINGLE_STEP` after the write.

use std::collections::HashSet;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

use windows_sys::Win32::Foundation::{CloseHandle, EXCEPTION_SINGLE_STEP, INVALID_HANDLE_VALUE};
use windows_sys::Win32::System::Diagnostics::Debug::{
    AddVectoredExceptionHandler, CONTEXT, CONTEXT_DEBUG_REGISTERS_AMD64, EXCEPTION_POINTERS,
    SetThreadContext,
};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcessId, GetCurrentThreadId, OpenThread, THREAD_GET_CONTEXT, THREAD_SET_CONTEXT,
};

use crate::crash::locate;

/// The watched words: (address, len); empty until [`start`].
static WATCHED: std::sync::OnceLock<Vec<(usize, usize)>> = std::sync::OnceLock::new();
/// Hits since the start.
static HITS: AtomicU64 = AtomicU64::new(0);
/// Hits written to the log as they happen; later ones only to the ring.
const LOGGED: u64 = 400;
/// The last hits: (thread, code address and the frames' above it, values of
/// the watched words after).
static RING: Mutex<Vec<(u32, [usize; FRAMES], [u64; 4])>> = Mutex::new(Vec::new());
/// Frames kept per hit.
const FRAMES: usize = 6;
const RING_LEN: usize = 64;
/// Threads armed so far.
static ARMED: AtomicUsize = AtomicUsize::new(0);

/// Reads `VICTORY_HW_WATCH` and, if set, arms the watches on every thread,
/// and on new ones as they appear (looked for every 200 ms).
pub fn start() {
    let Ok(list) = std::env::var("VICTORY_HW_WATCH") else {
        return;
    };
    let mut reads = Vec::new();
    let watched: Vec<(usize, usize)> = list
        .split(',')
        .filter_map(|w| {
            let mut parts = w.trim().split(':');
            let at = usize::from_str_radix(parts.next()?.trim_start_matches("0x"), 16).ok()?;
            let len = parts.next().unwrap_or("8").parse().ok().filter(|l: &usize| [1, 2, 4, 8].contains(l))?;
            reads.push(parts.next() == Some("rw"));
            (at % len == 0).then_some((at, len))
        })
        .take(4)
        .collect();
    if watched.is_empty() || WATCHED.set(watched.clone()).is_err() {
        return;
    }
    // SAFETY: the handler only reads the exception and the watched words.
    unsafe { AddVectoredExceptionHandler(1, Some(on_step)) };
    let dr7 = control(&watched, &reads);
    let spawned = std::thread::Builder::new().name("victory-hw-watch".into()).spawn(move || {
        let mut seen = HashSet::new();
        let mut regions = vec![None; watched.len()];
        loop {
            arm_new(&watched, dr7, &mut seen);
            for (&(at, _), was) in watched.iter().zip(&mut regions) {
                let now = region(at);
                if *was != Some(now) {
                    tracing::info!(
                        address = format_args!("{at:#x}"),
                        base = format_args!("{:#x}", now.0),
                        allocation = format_args!("{:#x}", now.1),
                        size = format_args!("{:#x}", now.2),
                        state = format_args!("{:#x}", now.3),
                        kind = format_args!("{:#x}", now.4),
                        "a watched word's memory changed (VICTORY_HW_WATCH)"
                    );
                    *was = Some(now);
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
    });
    tracing::info!(
        watched = ?WATCHED.get().map(|w| w.iter().map(|(a, l)| format!("{a:#x}:{l}")).collect::<Vec<_>>()),
        started = spawned.is_ok(),
        "writes watched by the debug registers (VICTORY_HW_WATCH)"
    );
}

/// What the host says of the memory at `at`: (region base, allocation base,
/// region size, state, type).
fn region(at: usize) -> (usize, usize, usize, u32, u32) {
    use windows_sys::Win32::System::Memory::{MEMORY_BASIC_INFORMATION, VirtualQuery};
    let mut info = MEMORY_BASIC_INFORMATION::default();
    // SAFETY: writes `info` alone.
    unsafe { VirtualQuery(at as *const _, &mut info, size_of::<MEMORY_BASIC_INFORMATION>()) };
    (info.BaseAddress as usize, info.AllocationBase as usize, info.RegionSize, info.State, info.Type)
}

/// DR7 for the watches: each enabled locally, break on writes (and reads
/// for `:rw`), its length.
fn control(watched: &[(usize, usize)], reads: &[bool]) -> u64 {
    watched.iter().enumerate().fold(0, |dr7, (i, &(_, len))| {
        let access = if reads.get(i) == Some(&true) { 0b11 } else { 0b01 };
        let size = match len {
            1 => 0b00,
            2 => 0b01,
            8 => 0b10,
            _ => 0b11,
        };
        dr7 | 1 << (2 * i) | (access | size << 2) << (16 + 4 * i)
    })
}

/// Arms the watches on the process's threads not in `seen`.
fn arm_new(watched: &[(usize, usize)], dr7: u64, seen: &mut HashSet<u32>) {
    // SAFETY: a snapshot of the system's threads, closed below.
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) };
    if snapshot == INVALID_HANDLE_VALUE {
        return;
    }
    // SAFETY: plain query.
    let (process, me) = unsafe { (GetCurrentProcessId(), GetCurrentThreadId()) };
    let mut entry = THREADENTRY32 { dwSize: size_of::<THREADENTRY32>() as u32, ..Default::default() };
    let mut failed = 0;
    // SAFETY: `entry` is sized for the walk.
    let mut more = unsafe { Thread32First(snapshot, &mut entry) } != 0;
    while more {
        let tid = entry.th32ThreadID;
        if entry.th32OwnerProcessID == process && tid != me && seen.insert(tid) {
            if arm(tid, watched, dr7) {
                ARMED.fetch_add(1, Ordering::Relaxed);
            } else {
                failed += 1;
            }
        }
        // SAFETY: as above.
        more = unsafe { Thread32Next(snapshot, &mut entry) } != 0;
    }
    // SAFETY: the snapshot opened above.
    unsafe { CloseHandle(snapshot) };
    if failed != 0 {
        tracing::warn!(failed, armed = ARMED.load(Ordering::Relaxed), "threads whose debug registers could not be set");
    }
}

/// Sets thread `tid`'s debug registers to the watches.
fn arm(tid: u32, watched: &[(usize, usize)], dr7: u64) -> bool {
    // SAFETY: a handle of a thread of ours, closed below.
    let thread = unsafe { OpenThread(THREAD_SET_CONTEXT | THREAD_GET_CONTEXT, 0, tid) };
    if thread.is_null() {
        return false;
    }
    let mut context = CONTEXT { ContextFlags: CONTEXT_DEBUG_REGISTERS_AMD64, ..Default::default() };
    let at = |i: usize| watched.get(i).map_or(0, |w| w.0 as u64);
    (context.Dr0, context.Dr1, context.Dr2, context.Dr3) = (at(0), at(1), at(2), at(3));
    context.Dr7 = dr7;
    // SAFETY: only the debug registers are set, for a thread of ours.
    let set = unsafe { SetThreadContext(thread, &context) } != 0;
    // SAFETY: opened above.
    unsafe { CloseHandle(thread) };
    set
}

/// The watched words' values now.
fn values() -> [u64; 4] {
    let mut v = [0; 4];
    for (i, &(at, len)) in WATCHED.get().into_iter().flatten().enumerate() {
        // SAFETY: the word was just written, so it is mapped; read as its size.
        v[i] = unsafe {
            match len {
                1 => u64::from((at as *const u8).read_volatile()),
                2 => u64::from((at as *const u16).read_volatile()),
                4 => u64::from((at as *const u32).read_volatile()),
                _ => (at as *const u64).read_volatile(),
            }
        };
    }
    v
}

unsafe extern "system" fn on_step(info: *mut EXCEPTION_POINTERS) -> i32 {
    // SAFETY: the system passes valid exception pointers.
    let (record, context) = unsafe { (&*(*info).ExceptionRecord, &mut *(*info).ContextRecord) };
    // Every single step is taken for a hit: the title does not step itself,
    // and DR6 in the context Wine passes may be 0 (the server's view of the
    // registers of a thread another one armed is not fetched).
    if record.ExceptionCode != EXCEPTION_SINGLE_STEP {
        return 0; // EXCEPTION_CONTINUE_SEARCH
    }
    let which = context.Dr6 & 0xf;
    context.Dr6 = 0;
    // SAFETY: plain query.
    let tid = unsafe { GetCurrentThreadId() };
    let v = values();
    // Who called the copy routine that wrote, and who called that.
    let mut frames = [0; FRAMES];
    for (to, pc) in frames.iter_mut().zip(crate::crash::unwind(*context)) {
        *to = pc as usize;
    }
    let stack = || frames.iter().take_while(|&&pc| pc != 0).map(|&pc| locate(pc)).collect::<Vec<_>>().join(" < ");
    let n = HITS.fetch_add(1, Ordering::Relaxed);
    if n < LOGGED || v.contains(&0) {
        tracing::info!(
            hit = n,
            tid,
            which,
            stack = %stack(),
            values = ?v.map(|x| format!("{x:#x}")),
            "a watched word was written (VICTORY_HW_WATCH)"
        );
    }
    if let Ok(mut ring) = RING.try_lock() {
        if ring.len() == RING_LEN {
            ring.remove(0);
        }
        ring.push((tid, frames, v));
    }
    -1 // EXCEPTION_CONTINUE_EXECUTION
}

/// The last hits, a line each, for the crash report; nothing unless watching.
pub(crate) fn recent() -> String {
    if WATCHED.get().is_none() {
        return String::new();
    }
    let Ok(ring) = RING.try_lock() else {
        return String::new();
    };
    let mut text = format!(
        "  watched writes: {} hits, {} threads armed; the last {}:\n",
        HITS.load(Ordering::Relaxed),
        ARMED.load(Ordering::Relaxed),
        ring.len()
    );
    for (tid, frames, v) in ring.iter() {
        let stack: Vec<_> = frames.iter().take_while(|&&pc| pc != 0).map(|&pc| locate(pc)).collect();
        text.push_str(&format!("    tid {tid} values {v:x?} by {}\n", stack.join(" < ")));
    }
    text
}
