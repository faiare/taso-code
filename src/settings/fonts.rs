//! エディタとターミナルに使えるフォント。等幅のものだけを使う。
//!
//! ターミナルは文字を格子に置き、エディタは長い行の幅を文字の数から求めるので、どちらも等幅を
//! 前提にしている。等幅かどうかは、英数字の幅を測って決める（フォントが名乗る「等幅」の印は、
//! 全角が半角の 2 倍の幅の日本語のフォントには付いていないことがある）。

use gpui_kit::{App, SharedString, Task, font, px};

/// 幅を比べる文字。等幅でなければ、どれかの幅が違う。
const SAMPLES: [char; 5] = ['i', 'm', 'W', '0', '.'];

/// 幅がすべて同じか。測れない文字（`None`）があれば、等幅とみなさない。
fn all_same(widths: impl IntoIterator<Item = Option<f64>>) -> bool {
    let mut widths = widths.into_iter();
    let Some(Some(first)) = widths.next() else {
        return false;
    };
    first > 0. && widths.all(|width| width.is_some_and(|width| (width - first).abs() < 0.01))
}

/// `family` が入っていて、等幅か。
pub fn is_usable(family: &str, cx: &App) -> bool {
    let text_system = cx.text_system();
    let id = text_system.resolve_font(&font(SharedString::from(family.to_owned())));
    // 入っていないフォントは、どれも同じ代わりのフォントになる。
    let missing = text_system.resolve_font(&font("taso-code-font-that-is-not-installed"));
    id != missing
        && all_same(SAMPLES.map(|sample| {
            let advance = text_system.advance(id, px(100.), sample).ok()?;
            Some(f64::from(f32::from(advance.width)))
        }))
}

/// 入っている等幅のフォントの名前。名前の順。
///
/// すべてのフォントを調べるので時間がかかる。起動時には呼ばない。
#[cfg(target_os = "macos")]
pub fn monospace_families(cx: &App) -> Task<Vec<SharedString>> {
    use gpui_kit::AppContext as _;

    // GPUI で調べると、読み込んだすべてのフォントを終了まで持ち続けるので、OS に直接尋ねる。
    cx.background_spawn(async { macos::monospace_families() })
}

#[cfg(not(target_os = "macos"))]
pub fn monospace_families(cx: &App) -> Task<Vec<SharedString>> {
    let names = cx.text_system().all_font_names();
    Task::ready(
        names
            .into_iter()
            .filter(|name| is_usable(name, cx))
            .map(SharedString::from)
            .collect(),
    )
}

#[cfg(target_os = "macos")]
mod macos {
    use core_text::font::{CTFont, new_from_name};
    use core_text::font_descriptor::kCTFontOrientationDefault;
    use core_text::font_manager::copy_available_font_family_names;
    use gpui_kit::SharedString;

    use super::{SAMPLES, all_same};

    pub fn monospace_families() -> Vec<SharedString> {
        let mut names: Vec<String> = copy_available_font_family_names()
            .iter()
            .map(|name| name.to_string())
            // `.` で始まるものは、OS が内部で使う。
            .filter(|name| !name.starts_with('.') && is_monospace(name))
            .collect();
        names.sort_unstable_by_key(|name| name.to_lowercase());
        names.into_iter().map(SharedString::from).collect()
    }

    fn is_monospace(family: &str) -> bool {
        // 名前に合うものがなければ別のフォントが返るので、名前を確かめる。
        new_from_name(family, 100.)
            .is_ok_and(|font| font.family_name() == family && all_same(widths(&font)))
    }

    #[expect(
        unsafe_code,
        reason = "Core Text の幅の問い合わせ。渡す配列は、どれも SAMPLES と同じ長さ"
    )]
    fn widths(font: &CTFont) -> [Option<f64>; SAMPLES.len()] {
        const COUNT: isize = SAMPLES.len().cast_signed();
        let characters = SAMPLES.map(|sample| sample as u16);
        let mut glyphs = [0; SAMPLES.len()];
        // SAFETY: どちらのポインタも、`COUNT` 個の要素を持つ配列を指す。
        let found = unsafe {
            font.get_glyphs_for_characters(characters.as_ptr(), glyphs.as_mut_ptr(), COUNT)
        };
        if !found {
            return [None; SAMPLES.len()];
        }
        glyphs.map(|glyph| {
            // SAFETY: 1 つのグリフを渡し、個別の幅は受け取らない（null を渡せる）。
            Some(unsafe {
                font.get_advances_for_glyphs(
                    kCTFontOrientationDefault,
                    &raw const glyph,
                    std::ptr::null_mut(),
                    1,
                )
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::all_same;

    #[test]
    fn only_equal_widths_count_as_monospace() {
        assert!(all_same([Some(60.), Some(60.001), Some(60.)]));
        assert!(!all_same([Some(60.), Some(30.)]));
        assert!(!all_same([Some(60.), None]));
        assert!(!all_same([Some(0.), Some(0.)]));
        assert!(!all_same([]));
    }

    /// macOS に必ず入っているフォントで、本物の幅を確かめる。
    #[cfg(target_os = "macos")]
    #[test]
    fn the_list_has_monospace_fonts_only() {
        let names = super::macos::monospace_families();
        for name in ["Menlo", "Monaco", "Courier New"] {
            assert!(names.iter().any(|found| found == name), "{name}: {names:?}");
        }
        for name in ["Helvetica", "Times New Roman"] {
            assert!(!names.iter().any(|found| found == name), "{name}");
        }
    }
}
