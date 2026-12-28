//! 絞り込みのメニューと、選んでいる条件の札。

use std::collections::BTreeSet;

use gpui_kit::component::Sizable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::{App, Context, Entity, SharedString, Styled as _, Window, px};

use super::ItemList;
use super::filter::{Filter, ME, ReviewFilter, StateFilter, shown_name, typed_name};
use crate::github::ItemKind;
use crate::github::visible::visible;
use crate::localization::{tr, tr_format};
use crate::name_dialog::{self, NamePrompt};

/// 候補の並ぶメニューの高さの上限。
const MAX_HEIGHT: f32 = 400.;

/// 名前で絞る条件。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Named {
    Author,
    Assignee,
    Label,
}

impl Named {
    fn title(self) -> &'static str {
        match self {
            Self::Author => tr!("作成者", "Author", "작성자"),
            Self::Assignee => tr!("担当", "Assignee", "담당자"),
            Self::Label => tr!("ラベル", "Label", "레이블"),
        }
    }

    fn any(self) -> &'static str {
        match self {
            Self::Author => tr!("すべての作成者", "Any author", "모든 작성자"),
            Self::Assignee => tr!("担当を問わない", "Any assignee", "모든 담당자"),
            Self::Label => tr!("ラベルを問わない", "Any label", "모든 레이블"),
        }
    }

    fn is_empty(self, filter: &Filter) -> bool {
        match self {
            Self::Author => filter.author.is_none(),
            Self::Assignee => filter.assignee.is_none(),
            Self::Label => filter.labels.is_empty(),
        }
    }

    fn contains(self, filter: &Filter, name: &str) -> bool {
        match self {
            Self::Author => filter.author.as_deref() == Some(name),
            Self::Assignee => filter.assignee.as_deref() == Some(name),
            Self::Label => filter.labels.iter().any(|label| label == name),
        }
    }

    fn clear(self, filter: &mut Filter) {
        match self {
            Self::Author => filter.author = None,
            Self::Assignee => filter.assignee = None,
            Self::Label => filter.labels.clear(),
        }
    }

    /// ラベルは足し（すべてが付いたものに絞る）、ほかは替える。
    fn add(self, filter: &mut Filter, name: String) {
        match self {
            Self::Author => filter.author = Some(name),
            Self::Assignee => filter.assignee = Some(name),
            Self::Label => {
                if !filter.labels.contains(&name) {
                    filter.labels.push(name);
                }
            }
        }
    }

    fn remove(self, filter: &mut Filter, name: &str) {
        match self {
            Self::Author | Self::Assignee => self.clear(filter),
            Self::Label => filter.labels.retain(|label| label != name),
        }
    }

    fn shown(self, name: &str) -> &str {
        match self {
            Self::Author | Self::Assignee => shown_name(name),
            Self::Label => name,
        }
    }

    /// メニューに並べる名前。これまでに読んだものと、選んでいるもの。
    fn candidates(self, list: &ItemList) -> Vec<String> {
        let selected: Vec<&String> = match self {
            Self::Author => list.filter.author.iter().collect(),
            Self::Assignee => list.filter.assignee.iter().collect(),
            Self::Label => list.filter.labels.iter().collect(),
        };
        let known = match self {
            Self::Author | Self::Assignee => &list.known_people,
            Self::Label => &list.known_labels,
        };
        let names: BTreeSet<&String> = known.iter().chain(selected).collect();
        let me = (self != Self::Label).then(|| ME.to_owned());
        me.into_iter()
            .chain(names.into_iter().filter(|name| *name != ME).cloned())
            .collect()
    }
}

fn item(
    list: &Entity<ItemList>,
    label: impl Into<SharedString>,
    checked: bool,
    change: impl Fn(&mut Filter) + 'static,
) -> PopupMenuItem {
    let list = list.clone();
    PopupMenuItem::new(visible(label))
        .checked(checked)
        .on_click(move |_, _, cx| list.update(cx, |list, cx| list.change_filter(&change, cx)))
}

/// 絞り込みのメニュー。
pub fn menu(
    mut menu: PopupMenu,
    list: &Entity<ItemList>,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let kind = list.read(cx).kind;
    let filter = list.read(cx).filter.clone();
    menu = menu.label(tr!("状態", "State", "상태"));
    for &state in StateFilter::choices(kind) {
        let checked = filter.state == state;
        menu = menu.item(item(list, state.label(kind), checked, move |filter| {
            filter.state = state;
        }));
    }
    menu = menu.separator();
    if kind == ItemKind::PullRequest {
        let (list, selected) = (list.clone(), filter.review);
        menu = menu.submenu(
            tr!("レビュー", "Review", "리뷰"),
            window,
            cx,
            move |menu, _, _| {
                let any = item(
                    &list,
                    tr!("レビューを問わない", "Any review", "모든 리뷰"),
                    selected.is_none(),
                    |filter| filter.review = None,
                );
                ReviewFilter::ALL
                    .into_iter()
                    .fold(menu.item(any), |menu, review| {
                        let checked = selected == Some(review);
                        menu.item(item(&list, review.label(), checked, move |filter| {
                            filter.review = Some(review);
                        }))
                    })
            },
        );
    }
    for named in [Named::Author, Named::Assignee, Named::Label] {
        let list = list.clone();
        menu = menu.submenu(named.title(), window, cx, move |menu, _, cx| {
            name_menu(menu, named, &list, cx)
        });
    }
    menu
}

fn name_menu(menu: PopupMenu, named: Named, list: &Entity<ItemList>, cx: &App) -> PopupMenu {
    let shown = list.read(cx);
    let prompt_list = list.clone();
    let menu = menu
        .scrollable(true)
        .max_h(px(MAX_HEIGHT))
        .item(item(
            list,
            named.any(),
            named.is_empty(&shown.filter),
            move |filter| named.clear(filter),
        ))
        .item(
            PopupMenuItem::new(tr!("名前を入力…", "Enter a name…", "이름 입력…"))
                .on_click(move |_, window, cx| prompt(named, &prompt_list, window, cx)),
        )
        .separator();
    named
        .candidates(shown)
        .into_iter()
        .fold(menu, |menu, name| {
            let checked = named.contains(&shown.filter, &name);
            let label = named.shown(&name).to_owned();
            menu.item(item(list, label, checked, move |filter| {
                if checked {
                    named.remove(filter, &name);
                } else {
                    named.add(filter, name.clone());
                }
            }))
        })
}

/// まだ読んでいない人やラベルの名前を尋ねる。
fn prompt(named: Named, list: &Entity<ItemList>, window: &mut Window, cx: &mut App) {
    let title = match named {
        Named::Author => tr!("作成者で絞り込む", "Filter by author", "작성자로 필터"),
        Named::Assignee => tr!("担当で絞り込む", "Filter by assignee", "담당자로 필터"),
        Named::Label => tr!("ラベルで絞り込む", "Filter by label", "레이블로 필터"),
    };
    let list = list.clone();
    name_dialog::open(
        NamePrompt {
            title: title.into(),
            initial: String::new(),
            selected: None,
            ok_label: tr!("絞り込む", "Filter", "필터"),
            checkbox: None,
            blank: None,
        },
        move |name, _, _, cx| {
            let name = match named {
                Named::Author | Named::Assignee => typed_name(name),
                Named::Label => name.to_owned(),
            };
            list.update(cx, |list, cx| {
                list.change_filter(|filter| named.add(filter, name.clone()), cx);
            });
            Ok(())
        },
        window,
        cx,
    );
}

/// 選んでいる条件と、それぞれをやめるボタン。検索欄の語は、欄で消せるので含まない。
pub fn chips(list: &ItemList, cx: &Context<ItemList>) -> Vec<Button> {
    let filter = &list.filter;
    let chip = |id: String, label: String, change: Box<dyn Fn(&mut Filter)>| {
        Button::new(SharedString::from(id))
            .secondary()
            .xsmall()
            .max_w_full()
            .icon(gpui_kit::component::IconName::Close)
            .label(visible(label))
            .tooltip(tr!(
                "この絞り込みを解除",
                "Clear this filter",
                "이 필터 해제"
            ))
            .on_click(cx.listener(move |list, _, _, cx| list.change_filter(&change, cx)))
    };
    let mut chips = Vec::new();
    if filter.state != StateFilter::default() {
        chips.push(chip(
            "clear-state".to_owned(),
            filter.state.label(list.kind).to_owned(),
            Box::new(|filter| filter.state = StateFilter::default()),
        ));
    }
    if let Some(review) = filter.review {
        chips.push(chip(
            "clear-review".to_owned(),
            review.label().to_owned(),
            Box::new(|filter| filter.review = None),
        ));
    }
    if let Some(author) = &filter.author {
        let name = shown_name(author);
        chips.push(chip(
            "clear-author".to_owned(),
            tr_format!("作成者: {name}", "Author: {name}", "작성자: {name}"),
            Box::new(|filter| filter.author = None),
        ));
    }
    if let Some(assignee) = &filter.assignee {
        let name = shown_name(assignee);
        chips.push(chip(
            "clear-assignee".to_owned(),
            tr_format!("担当: {name}", "Assignee: {name}", "담당자: {name}"),
            Box::new(|filter| filter.assignee = None),
        ));
    }
    for label in &filter.labels {
        let removed = label.clone();
        chips.push(chip(
            format!("clear-label:{label}"),
            label.clone(),
            Box::new(move |filter| Named::Label.remove(filter, &removed)),
        ));
    }
    if chips.len() > 1 {
        chips.push(
            Button::new("clear-filters")
                .ghost()
                .xsmall()
                .label(tr!("すべて解除", "Clear all", "모두 해제"))
                .on_click(cx.listener(|list, _, _, cx| {
                    // 語は欄に出ているので残す。
                    list.change_filter(
                        |filter| {
                            *filter = Filter {
                                text: std::mem::take(&mut filter.text),
                                ..Filter::default()
                            };
                        },
                        cx,
                    );
                })),
        );
    }
    chips
}
