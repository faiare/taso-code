//! Shift を 2 度続けて押したかを見分ける。

use std::time::{Duration, Instant};

use gpui_kit::Modifiers;

/// 1 度押してから離すまでと、離してから次に押すまでの、最も長い時間。
const INTERVAL: Duration = Duration::from_millis(300);

/// 押している・離している間に、ほかのキーやマウスを使ったら数え直す。
#[derive(Debug, Default)]
pub struct DoubleShift(Step);

#[derive(Debug, Default)]
enum Step {
    #[default]
    Idle,
    /// `taps` 度押し終えた後に、押している。
    Down { taps: u8, at: Instant },
    /// 1 度押して離した。
    Up { at: Instant },
}

impl DoubleShift {
    /// 押している修飾キーが `modifiers` に変わった。2 度目を離したときに `true` を返す。
    pub fn modifiers_changed(&mut self, modifiers: Modifiers, now: Instant) -> bool {
        let recent = |at: Instant| now.duration_since(at) <= INTERVAL;
        let shift = modifiers == Modifiers::shift();
        let released = modifiers == Modifiers::default();
        let step = std::mem::take(&mut self.0);
        self.0 = match step {
            Step::Up { at } if shift && recent(at) => Step::Down { taps: 1, at: now },
            Step::Idle | Step::Up { .. } if shift => Step::Down { taps: 0, at: now },
            Step::Down { taps, at } if released && recent(at) => {
                if taps == 1 {
                    return true;
                }
                Step::Up { at: now }
            }
            _ => Step::Idle,
        };
        false
    }

    /// ほかのキーかマウスを使った。
    pub fn interrupt(&mut self) {
        self.0 = Step::Idle;
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use gpui_kit::Modifiers;

    use super::DoubleShift;

    /// `steps`（前からの時間・修飾キー）の順に変えて、最後に 2 度押したことになるか。
    fn pressed(steps: &[(u64, Modifiers)]) -> bool {
        let mut shift = DoubleShift::default();
        let mut now = Instant::now();
        let mut last = false;
        for (wait, modifiers) in steps {
            now += Duration::from_millis(*wait);
            assert!(!last, "途中で押したことになった");
            last = shift.modifiers_changed(*modifiers, now);
        }
        last
    }

    const NONE: Modifiers = Modifiers {
        control: false,
        alt: false,
        shift: false,
        platform: false,
        function: false,
    };

    #[test]
    fn two_quick_taps_count_as_a_double_press() {
        let shift = Modifiers::shift();
        assert!(pressed(&[(0, shift), (50, NONE), (100, shift), (50, NONE)]));
    }

    #[test]
    fn slow_or_single_taps_and_other_modifiers_do_not_count() {
        let shift = Modifiers::shift();
        let both = Modifiers {
            platform: true,
            ..shift
        };
        for steps in [
            &[(0, shift), (50, NONE)][..],
            &[(0, shift), (50, NONE), (400, shift), (50, NONE)],
            &[(0, shift), (400, NONE), (50, shift), (50, NONE)],
            &[(0, shift), (50, NONE), (50, shift), (400, NONE)],
            &[(0, shift), (50, both), (50, shift), (50, NONE)],
        ] {
            assert!(!pressed(steps), "{steps:?}");
        }
    }

    #[test]
    fn another_key_between_the_taps_starts_over() {
        let mut shift = DoubleShift::default();
        let now = Instant::now();
        shift.modifiers_changed(Modifiers::shift(), now);
        shift.interrupt();
        shift.modifiers_changed(NONE, now);
        shift.modifiers_changed(Modifiers::shift(), now);
        assert!(!shift.modifiers_changed(NONE, now));
        // 続けてもう 1 度押せば、2 度になる。
        shift.modifiers_changed(Modifiers::shift(), now);
        assert!(shift.modifiers_changed(NONE, now));
    }
}
