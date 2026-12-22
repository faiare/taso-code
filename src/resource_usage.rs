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

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::{CpuMeter, cpu_time, memory_bytes, percent};

    fn millis(ms: u64) -> Duration {
        Duration::from_millis(ms)
    }

    #[track_caller]
    fn assert_percent(used: Duration, elapsed: Duration, expected: f64) {
        let actual = percent(used, elapsed);
        assert!(
            (actual - expected).abs() < 1e-9,
            "{used:?} / {elapsed:?} は {expected}% のはずが {actual}%"
        );
    }

    #[test]
    fn using_one_core_for_the_whole_time_is_100_percent() {
        assert_percent(millis(2000), millis(2000), 100.);
    }

    #[test]
    fn using_a_part_of_the_time_is_proportional() {
        assert_percent(millis(500), millis(2000), 25.);
        assert_percent(Duration::ZERO, millis(2000), 0.);
    }

    #[test]
    fn using_several_cores_exceeds_100_percent() {
        assert_percent(millis(3000), millis(1000), 300.);
    }

    #[test]
    fn no_elapsed_time_is_0_percent() {
        assert_percent(Duration::ZERO, Duration::ZERO, 0.);
        assert_percent(millis(10), Duration::ZERO, 0.);
    }

    /// このプロセスが CPU を `amount` 使うまで回る。
    fn burn(amount: Duration) {
        let from = cpu_time();
        let deadline = Instant::now() + crate::test_wait::TIMEOUT;
        while cpu_time().saturating_sub(from) < amount {
            assert!(Instant::now() < deadline, "CPU 時間が進みません");
            std::hint::spin_loop();
        }
    }

    // CPU 時間はプロセス全体の値で、並行するほかのテストの分も入るので、上限は確かめない。
    #[test]
    fn a_lap_after_busy_work_reports_usage() {
        let mut meter = CpuMeter::start();
        burn(millis(30));

        let usage = meter.lap();

        assert!(usage > 0., "使ったはずの CPU が {usage}%");
        assert!(usage.is_finite(), "{usage}");
    }

    #[test]
    fn each_lap_starts_the_next_measurement() {
        let mut meter = CpuMeter::start();
        burn(millis(10));
        let (at, used) = (meter.at, meter.used);

        meter.lap();

        assert!(meter.at > at, "測り始めの時刻が進んでいません");
        assert!(
            meter.used >= used + millis(10),
            "測り始めの CPU 時間が進んでいません"
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn the_memory_of_this_process_is_read_in_bytes() {
        let bytes = memory_bytes().expect("メモリを読めるはず");

        // テストのプロセスは 1 MiB より小さくならない（単位の取り違えを見つける）。
        assert!(bytes > 1024 * 1024, "{bytes} バイト");
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn the_memory_is_unknown_on_other_systems() {
        assert_eq!(memory_bytes(), None);
    }
}
