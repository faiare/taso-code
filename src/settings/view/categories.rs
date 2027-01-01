//! 設定の画面の分類。どの項目をどこに置くかと、項目の名前での検索。

use gpui_kit::SharedString;

use crate::localization::tr;
use crate::settings::Item;
use crate::settings::colors::ColorRole;

/// 左の一覧に並べる分類。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Category {
    General,
    Appearance,
    Formatting,
    Tools,
    Keymap,
}

impl Category {
    /// 並べる順。
    pub const ALL: [Self; 5] = [
        Self::General,
        Self::Appearance,
        Self::Formatting,
        Self::Tools,
        Self::Keymap,
    ];

    /// `item` を置く分類。
    fn of(item: Item) -> Self {
        match item {
            Item::Language
            | Item::UpdateCheck
            | Item::PreviewTabs
            | Item::InlayHints
            | Item::DependencyVersions => Self::General,
            Item::Theme
            | Item::LightColors
            | Item::DarkColors
            | Item::Colors
            | Item::FontFamily
            | Item::FontSize => Self::Appearance,
            Item::FormattingOrder | Item::LanguageFormatting => Self::Formatting,
            Item::ToolDirectories => Self::Tools,
            Item::Keymap | Item::Keys | Item::VimClipboard | Item::VimKeys => Self::Keymap,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::General => tr!("一般", "General", "일반"),
            Self::Appearance => tr!("外観", "Appearance", "모양"),
            Self::Formatting => tr!("コードの整形", "Code formatting", "코드 서식"),
            Self::Tools => tr!("ツールの場所", "Tool locations", "도구 위치"),
            Self::Keymap => tr!("キーマップ", "Keymap", "키맵"),
        }
    }

    /// 要素の ID。
    pub fn id(self) -> SharedString {
        let key = match self {
            Self::General => "general",
            Self::Appearance => "appearance",
            Self::Formatting => "formatting",
            Self::Tools => "tools",
            Self::Keymap => "keymap",
        };
        format!("category:{key}").into()
    }
}

/// 項目の名前。画面の行・既定に戻すボタン・検索で使う。
pub fn title(item: Item) -> &'static str {
    match item {
        Item::Language => tr!("言語", "Language", "언어"),
        Item::UpdateCheck => tr!(
            "アップデートを自動で確認",
            "Check for updates automatically",
            "업데이트 자동 확인"
        ),
        Item::PreviewTabs => tr!(
            "仮のタブで開く",
            "Open files in a preview tab",
            "임시 탭으로 열기"
        ),
        Item::InlayHints => tr!("インレイヒント", "Inlay hints", "인레이 힌트"),
        Item::DependencyVersions => tr!(
            "依存パッケージの版",
            "Dependency versions",
            "종속 패키지 버전"
        ),
        Item::Theme => tr!("テーマ", "Theme", "테마"),
        Item::LightColors => tr!("ライトの配色", "Light color scheme", "라이트 색 구성표"),
        Item::DarkColors => tr!("ダークの配色", "Dark color scheme", "다크 색 구성표"),
        Item::Colors => tr!("色の調整", "Custom colors", "색 조정"),
        Item::FontFamily => tr!("フォント", "Font", "글꼴"),
        Item::FontSize => tr!("フォントの大きさ", "Font size", "글꼴 크기"),
        Item::ToolDirectories => {
            tr!("探すディレクトリ", "Search directories", "검색할 디렉터리")
        }
        Item::FormattingOrder => {
            tr!("整形の手段と順番", "Formatting methods", "서식 지정 방법")
        }
        Item::LanguageFormatting => {
            tr!("言語ごとの整形", "Formatting by language", "언어별 서식")
        }
        Item::Keymap => tr!("キーの組", "Keymap preset", "키맵 프리셋"),
        Item::Keys => tr!("操作のキー", "Action shortcuts", "작업 단축키"),
        Item::VimClipboard => tr!(
            "Vim のレジスタをクリップボードと同期",
            "Sync Vim registers with the clipboard",
            "Vim 레지스터를 클립보드와 동기화"
        ),
        Item::VimKeys => tr!("Vim のモードの中のキー", "Vim key mappings", "Vim 키 매핑"),
    }
}

/// `item` を検索で見つける名前。
fn names(item: Item) -> Vec<&'static str> {
    let mut names = vec![title(item)];
    if item == Item::Colors {
        names.extend(ColorRole::ALL.map(ColorRole::name));
    }
    names
}

/// `query` に一致する分類と、その中で名前が一致した項目。空なら、すべての分類。
pub fn search(query: &str) -> Vec<(Category, Vec<&'static str>)> {
    let query = query.trim().to_lowercase();
    let matches = |name: &str| name.to_lowercase().contains(&query);
    Category::ALL
        .into_iter()
        .filter_map(|category| {
            if query.is_empty() {
                return Some((category, Vec::new()));
            }
            let items: Vec<_> = Item::ALL
                .into_iter()
                .filter(|item| Category::of(*item) == category)
                .flat_map(names)
                .filter(|name| matches(name))
                .collect();
            (!items.is_empty() || matches(category.name())).then_some((category, items))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{Category, search};

    #[test]
    fn every_category_is_listed_without_a_query() {
        let listed: Vec<_> = search("  ").into_iter().map(|(it, _)| it).collect();
        assert_eq!(listed, Category::ALL);
    }

    #[test]
    fn items_and_categories_are_found_by_name() {
        assert_eq!(
            search("大きさ"),
            [(Category::Appearance, vec!["フォントの大きさ"])]
        );
        assert_eq!(search("外観"), [(Category::Appearance, Vec::<&str>::new())]);
        assert_eq!(
            search("言語"),
            [
                (Category::General, vec!["言語"]),
                (Category::Formatting, vec!["言語ごとの整形"]),
            ]
        );
        assert_eq!(
            search("コメント"),
            [(Category::Appearance, vec!["コメント"])]
        );
        assert_eq!(search("存在しない").len(), 0);
    }
}
