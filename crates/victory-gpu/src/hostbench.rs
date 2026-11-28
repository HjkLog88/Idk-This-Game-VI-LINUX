//! `victory host-bench`: what the host's primitives that the layer leans on
//! cost on this PC, one at a time and without the title. Under Wine every one
//! of them is Wine's (and on the D3D12 side vkd3d-proton's), so this ranks
//! what a slow run may be paying for, and measures a change of the runtime
//! (another Proton, ntsync or fsync, a `VKD3D_CONFIG` switch) in seconds
//! instead of a play session.
//!
//! The process side: the performance counter, the heap (one thread and
//! eight), a lock, waits between two threads, memory queries and protection
//! in a reservation the size of the title's, the write watch, an exception's
//! round trip through a vectored handler, and a read through the kernel. The
//! D3D12 side, on a device of its own with a view heap the size of the
//! layer's: views made (a texture's first, one made before, buffers'),
//! descriptor copies, list calls recorded, and a submission waited for.
//!
//! Each line: nanoseconds a call, the median of five rounds of about 20 ms.

use std::ffi::c_void;
use std::hint::black_box;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::*};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::HANDLE;
use windows::Win32::Graphics::Direct3D::Fxc::D3DCompile;
use windows::Win32::Graphics::Direct3D::{D3D_FEATURE_LEVEL_12_0, ID3DBlob};
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::System::Threading::{CreateEventW, INFINITE, WaitForSingleObject};
use windows::core::{Interface, s};

/// One measured line: what, nanoseconds a call, calls a round.
struct Line {
    name: &'static str,
    ns: f64,
    calls: u64,
}

/// Runs `body(n)` (n calls of what is measured) with `n` doubled until a
/// round takes 20 ms, then five rounds: the median, per call.
fn time(name: &'static str, mut body: impl FnMut(u64)) -> Line {
    let mut n = 1u64;
    loop {
        let began = Instant::now();
        body(n);
        if began.elapsed() >= Duration::from_millis(20) || n >= 1 << 26 {
            break;
        }
        n *= 2;
    }
    let mut rounds: Vec<f64> = (0..5)
        .map(|_| {
            let began = Instant::now();
            body(n);
            began.elapsed().as_nanos() as f64 / n as f64
        })
        .collect();
    rounds.sort_by(f64::total_cmp);
    Line {
        name,
        ns: rounds[2],
        calls: n,
    }
}

/// What a measurement that runs once (first views of new objects) took a call.
fn once(name: &'static str, calls: u64, body: impl FnOnce()) -> Line {
    let began = Instant::now();
    body();
    Line {
        name,
        ns: began.elapsed().as_nanos() as f64 / calls.max(1) as f64,
        calls,
    }
}

/// The measurements whose names contain `only` (all without it), as lines.
pub fn run(only: Option<&str>) -> Vec<String> {
    let wanted = |name: &str| only.is_none_or(|o| name.contains(o));
    let mut out = vec![match crate::wine::version() {
        Some(w) => format!("host: Wine {w}"),
        None => "host: Windows (not Wine)".to_owned(),
    }];
    let mut lines = Vec::new();
    process(&wanted, &mut lines);
    if let Err(e) = d3d12(&wanted, &mut lines) {
        out.push(format!(
            "d3d12: no device or a step failed ({e}); the lines after it are left out"
        ));
    }
    out.push(format!(
        "{:32} {:>12}  {:>10}",
        "what", "ns a call", "calls"
    ));
    for l in lines {
        out.push(format!("{:32} {:>12.0}  {:>10}", l.name, l.ns, l.calls));
    }
    out
}

/// The process side.
fn process(wanted: &dyn Fn(&str) -> bool, lines: &mut Vec<Line>) {
    use windows_sys::Win32::System::Memory::*;
    use windows_sys::Win32::System::Performance::QueryPerformanceCounter;

    if wanted("qpc") {
        lines.push(time("qpc", |n| {
            let mut t = 0i64;
            for _ in 0..n {
                // SAFETY: an out value of ours.
                unsafe { QueryPerformanceCounter(&mut t) };
                black_box(t);
            }
        }));
    }
    if wanted("instant_now") {
        lines.push(time("instant_now", |n| {
            for _ in 0..n {
                black_box(Instant::now());
            }
        }));
    }
    if wanted("alloc_64") {
        lines.push(time("alloc_64", |n| {
            for _ in 0..n {
                black_box(Box::new([0u8; 64]));
            }
        }));
    }
    if wanted("alloc_64_8_threads") {
        lines.push(time("alloc_64_8_threads", |n| {
            std::thread::scope(|s| {
                for _ in 0..8 {
                    s.spawn(|| {
                        for _ in 0..n {
                            black_box(Box::new([0u8; 64]));
                        }
                    });
                }
            });
        }));
    }
    if wanted("mutex_uncontended") {
        let lock = std::sync::Mutex::new(0u64);
        lines.push(time("mutex_uncontended", |n| {
            for _ in 0..n {
                *lock.lock().unwrap() += 1;
            }
        }));
    }
    if wanted("event_ping_pong") {
        lines.push(event_ping_pong());
    }
    if wanted("park_ping_pong") {
        lines.push(park_ping_pong());
    }

    // A reservation the size of the title's GPU memory (24 GB), a block of
    // it committed: queries walk what they answer for.
    const RESERVED: usize = 24 << 30;
    // SAFETY: a reservation of our own, released below.
    let base =
        unsafe { VirtualAlloc(std::ptr::null(), RESERVED, MEM_RESERVE, PAGE_NOACCESS) } as usize;
    if base != 0 {
        let committed = base + (RESERVED / 2);
        // SAFETY: inside our reservation.
        let ok = !unsafe {
            VirtualAlloc(
                committed as *const c_void,
                64 << 20,
                MEM_COMMIT,
                PAGE_READWRITE,
            )
        }
        .is_null();
        let mut info: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
        let size = std::mem::size_of::<MEMORY_BASIC_INFORMATION>();
        if wanted("virtual_query_reserved_24g") {
            lines.push(time("virtual_query_reserved_24g", |n| {
                for _ in 0..n {
                    // SAFETY: an address of our reservation and an out struct of ours.
                    unsafe { VirtualQuery((base + (4 << 30)) as *const c_void, &mut info, size) };
                    black_box(info.RegionSize);
                }
            }));
        }
        if ok && wanted("virtual_query_committed_64m") {
            lines.push(time("virtual_query_committed_64m", |n| {
                for _ in 0..n {
                    // SAFETY: as above.
                    unsafe {
                        VirtualQuery((committed + (1 << 20)) as *const c_void, &mut info, size)
                    };
                    black_box(info.RegionSize);
                }
            }));
        }
        if ok && wanted("virtual_protect_64k") {
            let mut old = 0u32;
            lines.push(time("virtual_protect_64k", |n| {
                for i in 0..n {
                    let to = if i % 2 == 0 {
                        PAGE_READONLY
                    } else {
                        PAGE_READWRITE
                    };
                    // SAFETY: a committed block of ours.
                    unsafe { VirtualProtect(committed as *const c_void, 64 << 10, to, &mut old) };
                }
                // SAFETY: as above.
                unsafe {
                    VirtualProtect(
                        committed as *const c_void,
                        64 << 10,
                        PAGE_READWRITE,
                        &mut old,
                    )
                };
            }));
        }
        if ok && wanted("working_set_256_pages") {
            use windows_sys::Win32::System::ProcessStatus::{
                K32QueryWorkingSetEx, PSAPI_WORKING_SET_EX_INFORMATION,
            };
            use windows_sys::Win32::System::Threading::GetCurrentProcess;
            // What the texture pass asks instead of VirtualQuery (texture.rs
            // `readable`): 256 pages a question, here all of them there.
            for page in 0..256 {
                // SAFETY: committed pages of ours.
                unsafe { ((committed + (2 << 20) + page * 4096) as *mut u64).write_volatile(1) };
            }
            // SAFETY: plain data.
            let mut pages: [PSAPI_WORKING_SET_EX_INFORMATION; 256] = unsafe { std::mem::zeroed() };
            lines.push(time("working_set_256_pages", |n| {
                for _ in 0..n {
                    for (i, entry) in pages.iter_mut().enumerate() {
                        entry.VirtualAddress = (committed + (2 << 20) + i * 4096) as *mut _;
                    }
                    // SAFETY: 256 entries of the size given; our own process.
                    unsafe {
                        K32QueryWorkingSetEx(
                            GetCurrentProcess(),
                            pages.as_mut_ptr().cast(),
                            std::mem::size_of_val(&pages) as u32,
                        )
                    };
                    black_box(&pages);
                }
            }));
        }
        if ok && wanted("guard_fault_round_trip") {
            lines.push(guard_fault(committed));
        }
        // SAFETY: our reservation, nothing of it in use any more.
        unsafe { VirtualFree(base as *mut c_void, 0, MEM_RELEASE) };
    }

    if wanted("write_watch") {
        // Not in windows-sys' memory module.
        const MEM_WRITE_WATCH: u32 = 0x20_0000;
        const WRITE_WATCH_FLAG_RESET: u32 = 1;
        // 1 GB watched; each call: 16 pages written, then 64 MB asked and reset.
        const WATCHED: usize = 1 << 30;
        const ASKED: usize = 64 << 20;
        // SAFETY: memory of our own, released below.
        let watched = unsafe {
            VirtualAlloc(
                std::ptr::null(),
                WATCHED,
                MEM_RESERVE | MEM_COMMIT | MEM_WRITE_WATCH,
                PAGE_READWRITE,
            )
        } as usize;
        if watched != 0 {
            let mut found = vec![std::ptr::null_mut::<c_void>(); ASKED / 4096];
            let mut k = 0usize;
            lines.push(time("write_watch_16_of_64m", |n| {
                for _ in 0..n {
                    for p in 0..16 {
                        k = k.wrapping_mul(2862933555777941757).wrapping_add(3037000493);
                        let page = (k >> 20) % (ASKED / 4096);
                        // SAFETY: a committed page of ours.
                        unsafe { ((watched + page * 4096) as *mut u64).write_volatile(p) };
                    }
                    let (mut count, mut granularity) = (found.len(), 0u32);
                    // SAFETY: a watched range of ours; the buffer holds `count` entries.
                    unsafe {
                        GetWriteWatch(
                            WRITE_WATCH_FLAG_RESET,
                            watched as *const c_void,
                            ASKED,
                            found.as_mut_ptr(),
                            &mut count,
                            &mut granularity,
                        )
                    };
                    black_box(count);
                }
            }));
            // SAFETY: as above.
            unsafe { VirtualFree(watched as *mut c_void, 0, MEM_RELEASE) };
        }
    }
    if wanted("illegal_instruction_round_trip") {
        lines.push(illegal_instruction());
    }
    if wanted("read_process_memory_4k") {
        use windows_sys::Win32::System::Diagnostics::Debug::ReadProcessMemory;
        use windows_sys::Win32::System::Threading::GetCurrentProcess;
        let from = vec![7u8; 4096];
        let mut to = vec![0u8; 4096];
        lines.push(time("read_process_memory_4k", |n| {
            for _ in 0..n {
                let mut done = 0usize;
                // SAFETY: two buffers of ours of 4 KiB.
                unsafe {
                    ReadProcessMemory(
                        GetCurrentProcess(),
                        from.as_ptr().cast(),
                        to.as_mut_ptr().cast(),
                        4096,
                        &mut done,
                    )
                };
                black_box(done);
            }
        }));
    }
}

/// A round trip of two auto-reset events between two threads: what a wait
/// that another thread ends costs (ntsync, fsync or the server under Wine).
fn event_ping_pong() -> Line {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{CreateEventW, SetEvent, WaitForSingleObject};
    // SAFETY: two events of ours, closed below; handles are passed as numbers.
    let (ping, pong) = unsafe {
        (
            CreateEventW(std::ptr::null(), 0, 0, std::ptr::null()) as usize,
            CreateEventW(std::ptr::null(), 0, 0, std::ptr::null()) as usize,
        )
    };
    let stop = AtomicBool::new(false);
    let line = std::thread::scope(|s| {
        s.spawn(|| {
            loop {
                // SAFETY: our events, alive until the scope ends.
                unsafe { WaitForSingleObject(ping as _, u32::MAX) };
                if stop.load(Relaxed) {
                    break;
                }
                unsafe { SetEvent(pong as _) };
            }
        });
        let line = time("event_ping_pong", |n| {
            for _ in 0..n {
                // SAFETY: as above.
                unsafe {
                    SetEvent(ping as _);
                    WaitForSingleObject(pong as _, u32::MAX);
                }
            }
        });
        stop.store(true, Relaxed);
        // SAFETY: as above.
        unsafe { SetEvent(ping as _) };
        line
    });
    // SAFETY: ours, no longer waited on.
    unsafe {
        CloseHandle(ping as _);
        CloseHandle(pong as _);
    }
    line
}

/// The same with `std::thread::park` (the address waits Rust's own locks use).
fn park_ping_pong() -> Line {
    let main = std::thread::current();
    let turn = AtomicUsize::new(0);
    let stop = AtomicBool::new(false);
    std::thread::scope(|s| {
        let other = s.spawn(|| {
            while !stop.load(Acquire) {
                if turn.load(Acquire) == 1 {
                    turn.store(0, Release);
                    main.unpark();
                } else {
                    std::thread::park();
                }
            }
        });
        let line = time("park_ping_pong", |n| {
            for _ in 0..n {
                turn.store(1, Release);
                other.thread().unpark();
                while turn.load(Acquire) == 1 {
                    std::thread::park();
                }
            }
        });
        stop.store(true, Release);
        other.thread().unpark();
        line
    })
}

/// The block the vectored handler of [`guard_fault`] opens (0: none).
static GUARDED: AtomicUsize = AtomicUsize::new(0);
/// Whether [`illegal_instruction`]'s handler steps over a `ud2`.
static STEPPING: AtomicBool = AtomicBool::new(false);

unsafe extern "system" fn on_fault(
    info: *mut windows_sys::Win32::System::Diagnostics::Debug::EXCEPTION_POINTERS,
) -> i32 {
    use windows_sys::Win32::Foundation::{
        EXCEPTION_ACCESS_VIOLATION, EXCEPTION_ILLEGAL_INSTRUCTION,
    };
    use windows_sys::Win32::System::Diagnostics::Debug::{
        EXCEPTION_CONTINUE_EXECUTION, EXCEPTION_CONTINUE_SEARCH,
    };
    use windows_sys::Win32::System::Memory::{PAGE_READWRITE, VirtualProtect};
    // SAFETY: the system passes the exception being dispatched.
    let (record, context) = unsafe { (&*(*info).ExceptionRecord, &mut *(*info).ContextRecord) };
    let guarded = GUARDED.load(Relaxed);
    if record.ExceptionCode == EXCEPTION_ACCESS_VIOLATION && guarded != 0 {
        let at = record.ExceptionInformation[1];
        if (guarded..guarded + (64 << 10)).contains(&at) {
            let mut old = 0u32;
            // SAFETY: our own block.
            unsafe { VirtualProtect(guarded as *const c_void, 64 << 10, PAGE_READWRITE, &mut old) };
            return EXCEPTION_CONTINUE_EXECUTION;
        }
    }
    if record.ExceptionCode == EXCEPTION_ILLEGAL_INSTRUCTION && STEPPING.load(Relaxed) {
        // SAFETY: the faulting instruction is ours: `ud2`, two bytes.
        if unsafe { *(context.Rip as *const [u8; 2]) } == [0x0f, 0x0b] {
            context.Rip += 2;
            return EXCEPTION_CONTINUE_EXECUTION;
        }
    }
    EXCEPTION_CONTINUE_SEARCH
}

/// A guard's round trip: the block made read-only, a store into it faults,
/// the handler gives write access back and the store goes on (what the
/// layer's write guards cost a store). `virtual_protect_64k` is the part of
/// it that is the protection.
fn guard_fault(block: usize) -> Line {
    use windows_sys::Win32::System::Diagnostics::Debug::{
        AddVectoredExceptionHandler, RemoveVectoredExceptionHandler,
    };
    use windows_sys::Win32::System::Memory::{PAGE_READONLY, VirtualProtect};
    // SAFETY: ours, removed below.
    let handler = unsafe { AddVectoredExceptionHandler(1, Some(on_fault)) };
    GUARDED.store(block, Relaxed);
    let line = time("guard_fault_round_trip", |n| {
        let mut old = 0u32;
        for i in 0..n {
            // SAFETY: a committed block of ours; the handler opens it.
            unsafe {
                VirtualProtect(block as *const c_void, 64 << 10, PAGE_READONLY, &mut old);
                (block as *mut u64).write_volatile(i);
            }
        }
    });
    GUARDED.store(0, Relaxed);
    // SAFETY: the handler added above.
    unsafe { RemoveVectoredExceptionHandler(handler) };
    line
}

/// An exception's round trip with nothing else: `ud2` stepped over by a
/// vectored handler (what each console-only instruction emulated costs).
fn illegal_instruction() -> Line {
    use windows_sys::Win32::System::Diagnostics::Debug::{
        AddVectoredExceptionHandler, RemoveVectoredExceptionHandler,
    };
    // SAFETY: ours, removed below.
    let handler = unsafe { AddVectoredExceptionHandler(1, Some(on_fault)) };
    STEPPING.store(true, Relaxed);
    let line = time("illegal_instruction_round_trip", |n| {
        for _ in 0..n {
            // SAFETY: the handler steps over it.
            unsafe { std::arch::asm!("ud2") };
        }
    });
    STEPPING.store(false, Relaxed);
    // SAFETY: the handler added above.
    unsafe { RemoveVectoredExceptionHandler(handler) };
    line
}

/// The compute program the list calls bind: constants and one table of one
/// raw buffer.
const PROGRAM: &str = r#"
#define RS "RootConstants(num32BitConstants=4, b0), DescriptorTable(UAV(u0))"
cbuffer C : register(b0) { uint4 v; };
RWByteAddressBuffer o : register(u0);
[RootSignature(RS)]
[numthreads(1, 1, 1)]
void main() { o.Store(0, v.x); }
"#;

/// The views in the shader-visible heap, as the layer's host heap holds.
const VIEWS: u32 = 1_000_000;
/// Textures whose first view is made.
const TEXTURES: usize = 1024;

/// The D3D12 side.
fn d3d12(wanted: &dyn Fn(&str) -> bool, lines: &mut Vec<Line>) -> windows::core::Result<()> {
    let mut device: Option<ID3D12Device> = None;
    // SAFETY: an out value of ours.
    unsafe { D3D12CreateDevice(None, D3D_FEATURE_LEVEL_12_0, &mut device)? };
    let device = device.ok_or_else(windows::core::Error::empty)?;
    // SAFETY: COM calls on the device and objects made from it, with
    // descriptions and handles of ours that live through each call.
    unsafe {
        let kind = D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV;
        let visible: ID3D12DescriptorHeap =
            device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                Type: kind,
                NumDescriptors: VIEWS,
                Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                NodeMask: 0,
            })?;
        let staging: ID3D12DescriptorHeap =
            device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                Type: kind,
                NumDescriptors: 4096,
                ..Default::default()
            })?;
        let step = device.GetDescriptorHandleIncrementSize(kind) as usize;
        let visible_cpu = visible.GetCPUDescriptorHandleForHeapStart();
        let visible_gpu = visible.GetGPUDescriptorHandleForHeapStart();
        let staging_cpu = staging.GetCPUDescriptorHandleForHeapStart();
        let slot = |i: u64| D3D12_CPU_DESCRIPTOR_HANDLE {
            ptr: visible_cpu.ptr + (i as usize % VIEWS as usize) * step,
        };

        let default = D3D12_HEAP_PROPERTIES {
            Type: D3D12_HEAP_TYPE_DEFAULT,
            ..Default::default()
        };
        let buffer_desc = |size: u64, flags| D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Width: size,
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            Flags: flags,
            ..Default::default()
        };
        let texture_desc = |side: u64, levels: u16| D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: side,
            Height: side as u32,
            DepthOrArraySize: 1,
            MipLevels: levels,
            Format: DXGI_FORMAT_R8G8B8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            ..Default::default()
        };
        let committed = |desc: &D3D12_RESOURCE_DESC| -> windows::core::Result<ID3D12Resource> {
            let mut r: Option<ID3D12Resource> = None;
            device.CreateCommittedResource(
                &default,
                D3D12_HEAP_FLAG_NONE,
                desc,
                D3D12_RESOURCE_STATE_COMMON,
                None,
                &mut r,
            )?;
            r.ok_or_else(windows::core::Error::empty)
        };
        let buffer = committed(&buffer_desc(
            64 << 20,
            D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
        ))?;
        let texture = committed(&texture_desc(1024, 11))?;
        let texture_srv = |levels: u32, first: u32| D3D12_SHADER_RESOURCE_VIEW_DESC {
            Format: DXGI_FORMAT_R8G8B8A8_UNORM,
            ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
            Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
            Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                Texture2D: D3D12_TEX2D_SRV {
                    MostDetailedMip: first,
                    MipLevels: levels,
                    PlaneSlice: 0,
                    ResourceMinLODClamp: 0.0,
                },
            },
        };
        let buffer_srv =
            |format, first: u64, elements: u32, flags| D3D12_SHADER_RESOURCE_VIEW_DESC {
                Format: format,
                ViewDimension: D3D12_SRV_DIMENSION_BUFFER,
                Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                    Buffer: D3D12_BUFFER_SRV {
                        FirstElement: first,
                        NumElements: elements,
                        StructureByteStride: 0,
                        Flags: flags,
                    },
                },
            };

        if wanted("srv_texture_first_view") {
            let fresh: Vec<ID3D12Resource> = (0..TEXTURES)
                .map(|_| committed(&texture_desc(64, 1)))
                .collect::<windows::core::Result<_>>()?;
            let desc = texture_srv(1, 0);
            lines.push(once("srv_texture_first_view", TEXTURES as u64, || {
                for (i, t) in fresh.iter().enumerate() {
                    device.CreateShaderResourceView(t, Some(&desc), slot(i as u64));
                }
            }));
        }
        if wanted("srv_texture_made_before") {
            let desc = texture_srv(11, 0);
            lines.push(time("srv_texture_made_before", |n| {
                for i in 0..n {
                    device.CreateShaderResourceView(&texture, Some(&desc), slot(i));
                }
            }));
        }
        if wanted("srv_texture_levels_vary") {
            lines.push(time("srv_texture_levels_vary", |n| {
                for i in 0..n {
                    let first = (i % 11) as u32;
                    let desc = texture_srv(11 - first, first);
                    device.CreateShaderResourceView(&texture, Some(&desc), slot(i));
                }
            }));
        }
        if wanted("srv_buffer_raw_vary") {
            lines.push(time("srv_buffer_raw_vary", |n| {
                for i in 0..n {
                    let desc = buffer_srv(
                        DXGI_FORMAT_R32_TYPELESS,
                        (i % 65536) * 64,
                        1024,
                        D3D12_BUFFER_SRV_FLAG_RAW,
                    );
                    device.CreateShaderResourceView(&buffer, Some(&desc), slot(i));
                }
            }));
        }
        if wanted("srv_buffer_typed_first_view") {
            let fresh = committed(&buffer_desc(64 << 20, D3D12_RESOURCE_FLAG_NONE))?;
            lines.push(once("srv_buffer_typed_first_view", 8192, || {
                for i in 0..8192u64 {
                    let desc = buffer_srv(
                        DXGI_FORMAT_R32_UINT,
                        i * 64,
                        1024,
                        D3D12_BUFFER_SRV_FLAG_NONE,
                    );
                    device.CreateShaderResourceView(&fresh, Some(&desc), slot(i));
                }
            }));
        }
        if wanted("srv_buffer_typed_made_before") {
            lines.push(time("srv_buffer_typed_made_before", |n| {
                for i in 0..n {
                    let desc = buffer_srv(
                        DXGI_FORMAT_R32_UINT,
                        (i % 64) * 64,
                        1024,
                        D3D12_BUFFER_SRV_FLAG_NONE,
                    );
                    device.CreateShaderResourceView(&buffer, Some(&desc), slot(i));
                }
            }));
        }
        if wanted("uav_buffer_raw_vary") {
            lines.push(time("uav_buffer_raw_vary", |n| {
                for i in 0..n {
                    let desc = D3D12_UNORDERED_ACCESS_VIEW_DESC {
                        Format: DXGI_FORMAT_R32_TYPELESS,
                        ViewDimension: D3D12_UAV_DIMENSION_BUFFER,
                        Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 {
                            Buffer: D3D12_BUFFER_UAV {
                                FirstElement: (i % 65536) * 64,
                                NumElements: 1024,
                                StructureByteStride: 0,
                                CounterOffsetInBytes: 0,
                                Flags: D3D12_BUFFER_UAV_FLAG_RAW,
                            },
                        },
                    };
                    device.CreateUnorderedAccessView(
                        &buffer,
                        None::<&ID3D12Resource>,
                        Some(&desc),
                        slot(i),
                    );
                }
            }));
        }
        // Memory the CPU writes and reads through a map, of each kind the layer's host copies
        // use: a call is one MB (copies of title memory go into upload and custom heaps; what
        // shaders wrote comes back through read-back ones).
        let heaps = [
            ("upload", D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_UPLOAD, ..Default::default() }, D3D12_RESOURCE_STATE_GENERIC_READ),
            ("readback", D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_READBACK, ..Default::default() }, D3D12_RESOURCE_STATE_COPY_DEST),
            (
                "custom_write_back",
                D3D12_HEAP_PROPERTIES {
                    Type: D3D12_HEAP_TYPE_CUSTOM,
                    CPUPageProperty: D3D12_CPU_PAGE_PROPERTY_WRITE_BACK,
                    MemoryPoolPreference: D3D12_MEMORY_POOL_L0,
                    ..Default::default()
                },
                D3D12_RESOURCE_STATE_COMMON,
            ),
            (
                "custom_write_combine",
                D3D12_HEAP_PROPERTIES {
                    Type: D3D12_HEAP_TYPE_CUSTOM,
                    CPUPageProperty: D3D12_CPU_PAGE_PROPERTY_WRITE_COMBINE,
                    MemoryPoolPreference: D3D12_MEMORY_POOL_L0,
                    ..Default::default()
                },
                D3D12_RESOURCE_STATE_COMMON,
            ),
        ];
        const MB: usize = 1 << 20;
        let source = vec![0x5au8; 64 * MB];
        let mut sink = vec![0u8; 64 * MB];
        for (kind, properties, state) in &heaps {
            let write_name: &'static str = Box::leak(format!("map_write_1mb_{kind}").into_boxed_str());
            let read_name: &'static str = Box::leak(format!("map_read_1mb_{kind}").into_boxed_str());
            if !wanted(write_name) && !wanted(read_name) {
                continue;
            }
            let mut r: Option<ID3D12Resource> = None;
            if device
                .CreateCommittedResource(properties, D3D12_HEAP_FLAG_NONE, &buffer_desc(64 << 20, D3D12_RESOURCE_FLAG_NONE), *state, None, &mut r)
                .is_err()
            {
                continue;
            }
            let Some(r) = r else { continue };
            let mut at = std::ptr::null_mut();
            if r.Map(0, None, Some(&mut at)).is_err() || at.is_null() {
                continue;
            }
            let at = at.cast::<u8>();
            // Every page touched once first: what is timed is the memory, not its first faults.
            std::ptr::copy_nonoverlapping(source.as_ptr(), at, 64 * MB);
            if wanted(write_name) {
                lines.push(time(write_name, |n| {
                    for i in 0..n as usize {
                        std::ptr::copy_nonoverlapping(source.as_ptr().add(i % 64 * MB), at.add(i % 64 * MB), MB);
                    }
                }));
            }
            if wanted(read_name) {
                lines.push(time(read_name, |n| {
                    for i in 0..n as usize {
                        std::ptr::copy_nonoverlapping(at.add(i % 64 * MB), sink.as_mut_ptr().add(i % 64 * MB), MB);
                    }
                    black_box(&sink);
                }));
            }
            r.Unmap(0, None);
        }
        if wanted("map_write_1mb_plain_memory") {
            lines.push(time("map_write_1mb_plain_memory", |n| {
                for i in 0..n as usize {
                    std::ptr::copy_nonoverlapping(source.as_ptr().add(i % 64 * MB), sink.as_mut_ptr().add(i % 64 * MB), MB);
                }
                black_box(&sink);
            }));
        }
        if wanted("cbv_vary") {
            let address = buffer.GetGPUVirtualAddress();
            lines.push(time("cbv_vary", |n| {
                for i in 0..n {
                    let desc = D3D12_CONSTANT_BUFFER_VIEW_DESC {
                        BufferLocation: address + (i % 65536) * 256,
                        SizeInBytes: 256,
                    };
                    device.CreateConstantBufferView(Some(&desc), slot(i));
                }
            }));
        }
        // What the copies below copy: views made in the staging heap.
        let raw = buffer_srv(DXGI_FORMAT_R32_TYPELESS, 0, 1024, D3D12_BUFFER_SRV_FLAG_RAW);
        for i in 0..4096 {
            device.CreateShaderResourceView(
                &buffer,
                Some(&raw),
                D3D12_CPU_DESCRIPTOR_HANDLE {
                    ptr: staging_cpu.ptr + i * step,
                },
            );
        }
        for (name, count) in [("copy_descriptors_1", 1u32), ("copy_descriptors_64", 64)] {
            if wanted(name) {
                lines.push(time(name, |n| {
                    for i in 0..n {
                        let from = D3D12_CPU_DESCRIPTOR_HANDLE {
                            ptr: staging_cpu.ptr + (i as usize % (4096 - 64)) * step,
                        };
                        device.CopyDescriptorsSimple(count, slot(i * 64), from, kind);
                    }
                }));
            }
        }

        // List calls: a compute program bound and dispatched.
        let mut code: Option<ID3DBlob> = None;
        D3DCompile(
            PROGRAM.as_ptr().cast(),
            PROGRAM.len(),
            s!("bench"),
            None,
            None,
            s!("main"),
            s!("cs_5_1"),
            0,
            0,
            &mut code,
            None,
        )?;
        let code = code.ok_or_else(windows::core::Error::empty)?;
        let bytes =
            std::slice::from_raw_parts(code.GetBufferPointer().cast::<u8>(), code.GetBufferSize());
        let root: ID3D12RootSignature = device.CreateRootSignature(0, bytes)?;
        let pipeline: ID3D12PipelineState =
            device.CreateComputePipelineState(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
                pRootSignature: std::mem::transmute_copy(&root),
                CS: D3D12_SHADER_BYTECODE {
                    pShaderBytecode: bytes.as_ptr().cast(),
                    BytecodeLength: bytes.len(),
                },
                ..Default::default()
            })?;
        let uav = D3D12_UNORDERED_ACCESS_VIEW_DESC {
            Format: DXGI_FORMAT_R32_TYPELESS,
            ViewDimension: D3D12_UAV_DIMENSION_BUFFER,
            Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 {
                Buffer: D3D12_BUFFER_UAV {
                    FirstElement: 0,
                    NumElements: 1024,
                    Flags: D3D12_BUFFER_UAV_FLAG_RAW,
                    ..Default::default()
                },
            },
        };
        for i in 0..64 {
            device.CreateUnorderedAccessView(&buffer, None::<&ID3D12Resource>, Some(&uav), slot(i));
        }
        let queue: ID3D12CommandQueue = device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC {
            Type: D3D12_COMMAND_LIST_TYPE_DIRECT,
            ..Default::default()
        })?;
        let allocator: ID3D12CommandAllocator =
            device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT)?;
        let list: ID3D12GraphicsCommandList =
            device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None)?;
        let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE)?;
        let event: HANDLE = CreateEventW(None, false, false, None)?;
        let mut value = 0u64;
        let mut wait = |queue: &ID3D12CommandQueue| -> windows::core::Result<()> {
            value += 1;
            queue.Signal(&fence, value)?;
            if fence.GetCompletedValue() < value {
                fence.SetEventOnCompletion(value, event)?;
                WaitForSingleObject(event, INFINITE);
            }
            Ok(())
        };
        let bound = |list: &ID3D12GraphicsCommandList| {
            list.SetDescriptorHeaps(&[Some(visible.clone())]);
            list.SetComputeRootSignature(&root);
            list.SetPipelineState(&pipeline);
        };
        bound(&list);
        // Calls recorded on one list; it is closed and begun again every
        // 4096 (not run: the allocator may be reset, nothing of it is in use).
        let mut recorded = 0u64;
        let mut renew = |list: &ID3D12GraphicsCommandList| {
            recorded += 1;
            if recorded.is_multiple_of(4096) {
                let _ = list.Close();
                let _ = allocator.Reset();
                let _ = list.Reset(&allocator, None);
                bound(list);
            }
        };
        let constants = [1u32, 2, 3, 4];
        if wanted("record_table_dispatch") {
            lines.push(time("record_table_dispatch", |n| {
                for i in 0..n {
                    list.SetComputeRootDescriptorTable(
                        1,
                        D3D12_GPU_DESCRIPTOR_HANDLE {
                            ptr: visible_gpu.ptr + (i % 64) * step as u64,
                        },
                    );
                    list.Dispatch(1, 1, 1);
                    renew(&list);
                }
            }));
        }
        if wanted("record_constants") {
            lines.push(time("record_constants", |n| {
                for _ in 0..n {
                    list.SetComputeRoot32BitConstants(0, 4, constants.as_ptr().cast(), 0);
                    renew(&list);
                }
            }));
        }
        if wanted("record_uav_barrier") {
            let barrier = [D3D12_RESOURCE_BARRIER {
                Type: D3D12_RESOURCE_BARRIER_TYPE_UAV,
                Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
                Anonymous: D3D12_RESOURCE_BARRIER_0 {
                    UAV: std::mem::ManuallyDrop::new(D3D12_RESOURCE_UAV_BARRIER {
                        pResource: std::mem::ManuallyDrop::new(None),
                    }),
                },
            }];
            lines.push(time("record_uav_barrier", |n| {
                for _ in 0..n {
                    list.ResourceBarrier(&barrier);
                    renew(&list);
                }
            }));
        }
        if wanted("submit_and_wait") {
            // A list of one dispatch, run and waited for each time.
            let _ = list.Close();
            allocator.Reset()?;
            list.Reset(&allocator, None)?;
            bound(&list);
            list.SetComputeRootDescriptorTable(1, visible_gpu);
            list.SetComputeRoot32BitConstants(0, 4, constants.as_ptr().cast(), 0);
            list.Dispatch(1, 1, 1);
            list.Close()?;
            let run: ID3D12CommandList = list.cast()?;
            lines.push(time("submit_and_wait", |n| {
                for _ in 0..n {
                    queue.ExecuteCommandLists(&[Some(run.clone())]);
                    let _ = wait(&queue);
                }
            }));
        }
        let _ = wait(&queue);
        windows_sys::Win32::Foundation::CloseHandle(event.0);
    }
    Ok(())
}
