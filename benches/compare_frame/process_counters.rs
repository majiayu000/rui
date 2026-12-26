//! What a bench reads about its own process: retired instructions, memory and age.
//!
//! macOS reads `proc_pid_rusage`: `ri_instructions` for the whole process,
//! `ri_phys_footprint` for memory and `ri_proc_start_abstime` for age.
//!
//! Windows reports the working set, including shared pages, and CPU time across
//! all threads. Process age uses the system clock and can reflect clock changes.
//! The Windows APIs below do not provide retired instructions.
//!
//! Counts are in millions, NaN where a count is unavailable.
//!
//! Linux has no single equivalent, so each value comes from its closest honest stand-in:
//! - Instructions: `perf_event_open` with `PERF_COUNT_HW_INSTRUCTIONS`, user space only
//!   (unprivileged processes cannot count the kernel), inherited by the threads
//!   created after [`start`]. A second counter covers the calling thread alone, since
//!   a software Vulkan driver runs its "GPU" work on threads of this process.
//! - Memory: `Private_Dirty` from `/proc/self/smaps_rollup`, the pages only this process
//!   wrote. It is not `ri_phys_footprint` (no compressed pages, no GPU allocations
//!   outside the process), so it is printed under its own name.
//! - Age: `/proc/self/stat`'s start time, in clock ticks (10 ms on most kernels).

#[cfg(target_os = "macos")]
mod imp {
    unsafe extern "C" {
        fn proc_pid_rusage(pid: i32, flavor: i32, buffer: *mut u64) -> i32;
        fn mach_absolute_time() -> u64;
        fn mach_timebase_info(info: *mut [u32; 2]) -> i32;
    }

    pub const MEMORY_LABEL: &str = "footprint_mb";

    /// `rusage_info_v4` read as words: index 9 is `ri_phys_footprint`, 10
    /// `ri_proc_start_abstime`, 31 `ri_instructions`.
    fn rusage() -> [u64; 64] {
        let mut words = [0u64; 64];
        // SAFETY: flavor 4 writes a rusage_info_v4, far shorter than 64 words.
        let status = unsafe { proc_pid_rusage(std::process::id() as i32, 4, words.as_mut_ptr()) };
        assert_eq!(status, 0, "proc_pid_rusage failed");
        words
    }

    pub fn start() {}

    pub fn instructions_m() -> f64 {
        rusage()[31] as f64 / 1e6
    }

    pub fn memory_mb() -> f64 {
        rusage()[9] as f64 / 1_048_576.0
    }

    pub fn ms_since_process_start() -> f64 {
        let mut timebase = [0u32; 2];
        // SAFETY: writes a mach_timebase_info_data_t, two u32s.
        assert_eq!(unsafe { mach_timebase_info(&mut timebase) }, 0);
        // SAFETY: no preconditions.
        let ticks = unsafe { mach_absolute_time() }.saturating_sub(rusage()[10]);
        ticks as f64 * timebase[0] as f64 / timebase[1] as f64 / 1e6
    }
}

#[cfg(target_os = "linux")]
mod imp {
    use std::sync::OnceLock;

    pub const MEMORY_LABEL: &str = "private_dirty_mb";

    /// The process counter (inherited by new threads) and the calling thread's, or
    /// `None` where the CPU's counters cannot be opened.
    static COUNTERS: OnceLock<Option<(i32, i32)>> = OnceLock::new();

    /// A user-space instruction counter on this thread, and on threads it creates
    /// later when `inherit`.
    fn open(inherit: bool) -> std::io::Result<i32> {
        // `perf_event_attr` up to PERF_ATTR_SIZE_VER0 (64 bytes): type, size, config,
        // then the flag bits at byte 40.
        const PERF_TYPE_HARDWARE: u64 = 0;
        const PERF_COUNT_HW_INSTRUCTIONS: u64 = 1;
        const INHERIT: u64 = 1 << 1;
        const EXCLUDE_KERNEL: u64 = 1 << 5;
        const EXCLUDE_HV: u64 = 1 << 6;
        const PERF_FLAG_FD_CLOEXEC: libc::c_ulong = 1 << 3;
        let mut attr = [0u64; 8];
        attr[0] = PERF_TYPE_HARDWARE | (64 << 32);
        attr[1] = PERF_COUNT_HW_INSTRUCTIONS;
        attr[5] = EXCLUDE_KERNEL | EXCLUDE_HV | if inherit { INHERIT } else { 0 };
        // SAFETY: `attr` is a valid VER0 perf_event_attr; pid 0 and cpu -1 count the
        // calling thread on any CPU.
        let fd = unsafe {
            libc::syscall(
                libc::SYS_perf_event_open,
                attr.as_ptr(),
                0,
                -1,
                -1,
                PERF_FLAG_FD_CLOEXEC,
            )
        };
        if fd < 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(fd as i32)
    }

    fn read_m(fd: i32) -> f64 {
        let mut count = 0u64;
        // SAFETY: a counter fd without a read_format reads as one u64.
        let read = unsafe { libc::read(fd, (&raw mut count).cast(), 8) };
        assert_eq!(read, 8, "reading the instruction counter failed");
        count as f64 / 1e6
    }

    fn counters() -> Option<(i32, i32)> {
        *COUNTERS.get_or_init(
            || match open(true).and_then(|process| Ok((process, open(false)?))) {
                Ok(fds) => Some(fds),
                Err(err) => {
                    eprintln!(
                        "perf_event_open(PERF_COUNT_HW_INSTRUCTIONS) failed: {err}; instructions \
                     print as NaN. The CPU's counters are not exposed here (a VM without a \
                     virtual PMU, valgrind), or kernel.perf_event_paranoid is above 2."
                    );
                    None
                }
            },
        )
    }

    /// Opens the counters. Threads created before this are not counted, so `main`
    /// calls it first; the thread that calls it is the one [`thread_instructions_m`]
    /// counts.
    pub fn start() {
        counters();
    }

    pub fn instructions_m() -> f64 {
        counters().map_or(f64::NAN, |(process, _)| read_m(process))
    }

    pub fn thread_instructions_m() -> f64 {
        counters().map_or(f64::NAN, |(_, thread)| read_m(thread))
    }

    /// CPU time consumed by all threads, including driver workers. This clock
    /// does not require hardware performance counters or elevated privileges.
    pub fn process_cpu_time() -> Option<std::time::Duration> {
        let mut ts = libc::timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        // SAFETY: the output points to one writable timespec.
        let status = unsafe { libc::clock_gettime(libc::CLOCK_PROCESS_CPUTIME_ID, &mut ts) };
        (status == 0).then(|| std::time::Duration::new(ts.tv_sec as u64, ts.tv_nsec as u32))
    }

    pub fn memory_mb() -> f64 {
        let rollup = std::fs::read_to_string("/proc/self/smaps_rollup")
            .expect("reading /proc/self/smaps_rollup");
        let kb: u64 = rollup
            .lines()
            .find_map(|line| line.strip_prefix("Private_Dirty:"))
            .and_then(|rest| rest.trim().trim_end_matches("kB").trim().parse().ok())
            .expect("Private_Dirty in smaps_rollup");
        kb as f64 / 1024.0
    }

    pub fn ms_since_process_start() -> f64 {
        let stat = std::fs::read_to_string("/proc/self/stat").expect("reading /proc/self/stat");
        // Fields after the parenthesized name; start time is field 22 overall.
        let after_name = &stat[stat.rfind(')').expect("comm in /proc/self/stat") + 2..];
        let start_ticks: f64 = after_name
            .split(' ')
            .nth(19)
            .and_then(|field| field.parse().ok())
            .expect("start time in /proc/self/stat");
        // SAFETY: no preconditions.
        let ticks_per_s = unsafe { libc::sysconf(libc::_SC_CLK_TCK) } as f64;
        let mut now = libc::timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        // SAFETY: writes one timespec. The start time counts from boot, suspend included.
        assert_eq!(
            unsafe { libc::clock_gettime(libc::CLOCK_BOOTTIME, &mut now) },
            0
        );
        let now_ms = now.tv_sec as f64 * 1e3 + now.tv_nsec as f64 / 1e6;
        now_ms - start_ticks / ticks_per_s * 1e3
    }
}

#[cfg(target_os = "windows")]
mod imp {
    use std::time::Duration;
    use windows_sys::Win32::{
        Foundation::FILETIME,
        System::{
            ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS},
            SystemInformation::GetSystemTimePreciseAsFileTime,
            Threading::{GetCurrentProcess, GetProcessTimes},
        },
    };

    pub const MEMORY_LABEL: &str = "working_set_mb";

    pub fn start() {}

    pub fn instructions_m() -> f64 {
        f64::NAN
    }

    fn ticks(time: FILETIME) -> u64 {
        (u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime)
    }

    /// Creation time and total kernel plus user CPU time, in 100 ns units.
    fn process_times() -> Option<(u64, u64)> {
        let [mut created, mut exit, mut kernel, mut user] = [FILETIME::default(); 4];
        // SAFETY: the current process handle is valid and all four outputs
        // point to distinct, writable FILETIMEs. We do not read the exit time.
        let ok = unsafe {
            GetProcessTimes(
                GetCurrentProcess(),
                &mut created,
                &mut exit,
                &mut kernel,
                &mut user,
            )
        };
        (ok != 0).then(|| (ticks(created), ticks(kernel) + ticks(user)))
    }

    pub fn process_cpu_time() -> Option<Duration> {
        let (_, cpu) = process_times()?;
        cpu.checked_mul(100).map(Duration::from_nanos)
    }

    pub fn ms_since_process_start() -> f64 {
        let Some((created, _)) = process_times() else {
            return f64::NAN;
        };
        let mut now = FILETIME::default();
        // SAFETY: the output points to one writable FILETIME.
        unsafe { GetSystemTimePreciseAsFileTime(&mut now) };
        ticks(now)
            .checked_sub(created)
            .map_or(f64::NAN, |age| age as f64 / 10_000.0)
    }

    pub fn memory_mb() -> f64 {
        let size = size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
        let mut counters = PROCESS_MEMORY_COUNTERS {
            cb: size,
            ..Default::default()
        };
        // SAFETY: the buffer matches the size passed and the handle refers to this process.
        if unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut counters, size) } == 0 {
            return f64::NAN;
        }
        counters.WorkingSetSize as f64 / 1_048_576.0
    }
}

pub use imp::*;
