//! このアプリのプロセスが使っている CPU とメモリ。
//!
//! 言語サーバーやシェルなど、起動した子プロセスの分は含まない。

use std::time::{Duration, Instant};

use rustix::time::{ClockId, clock_gettime};

/// 前に尋ねてからの CPU 使用率を測る。
pub struct CpuMeter {
    at: Instant,
    used: Duration,
}

impl CpuMeter {
    /// いまから測り始める。
    pub fn start() -> Self {
        Self {
            at: Instant::now(),
            used: cpu_time(),
        }
    }

    /// 前に尋ねて（なければ測り始めて）からの使用率（%）。1 コアを使い切ると 100 になる。
    pub fn lap(&mut self) -> f64 {
        let now = Self::start();
        let percent = percent(now.used.saturating_sub(self.used), now.at - self.at);
        *self = now;
        percent
    }
}

/// `elapsed` の間に CPU を `used` だけ使ったときの使用率（%）。
fn percent(used: Duration, elapsed: Duration) -> f64 {
    if elapsed.is_zero() {
        return 0.;
    }
    used.as_secs_f64() / elapsed.as_secs_f64() * 100.
}

/// 起動してから、すべてのスレッドが使った CPU 時間。
fn cpu_time() -> Duration {
    clock_gettime(ClockId::ProcessCPUTime)
        .try_into()
        .unwrap_or_default()
}

/// 使っているメモリ（バイト）。アクティビティモニタの「メモリ」と同じ値。読めなければ `None`。
#[cfg(target_os = "macos")]
pub fn memory_bytes() -> Option<u64> {
    let pid = std::process::id().try_into().ok()?;
    // SAFETY: 整数と、整数の配列だけの構造体なので、すべて 0 でも正しい値になる。
    #[expect(unsafe_code)]
    let mut info: libc::rusage_info_v4 = unsafe { std::mem::zeroed() };
    // SAFETY: `RUSAGE_INFO_V4` に対応する大きさの、書き込める領域を渡している。
    #[expect(unsafe_code)]
    let result =
        unsafe { libc::proc_pid_rusage(pid, libc::RUSAGE_INFO_V4, (&raw mut info).cast()) };
    (result == 0).then_some(info.ri_phys_footprint)
}

#[cfg(not(target_os = "macos"))]
pub fn memory_bytes() -> Option<u64> {
    None
}
