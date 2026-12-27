//! 利用者への知らせ。
//!
//! 知らせたいことがあるビューやエンティティは [`Notice`] をイベントとして発行するだけで、
//! 出し方は決めない。`Workbench` がまとめて受け、[`Notifications`] が一時的な表示（トースト）と、
//! 後から読み返せる通知のツールウィンドウの一覧の両方に出す。ツールウィンドウのない単体のファイルの
//! ウィンドウ（`FileWindow`）は、トーストだけを出す。

use std::collections::VecDeque;
use std::fmt;
use std::rc::Rc;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::notification::{Notification, NotificationType};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{
    ActiveTheme as _, Icon, IconName, Sizable as _, StyledExt as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::{
    Anchor, AnyElement, App, Context, InteractiveElement as _, IntoElement, ParentElement as _,
    Render, Role, SharedString, StatefulInteractiveElement as _, Styled as _, TestSupportExt as _,
    Window, div, prelude::FluentBuilder as _,
};
use jiff::ZonedDateTime;

use crate::localization::tr;

/// 一覧に残す数。超えたら古いものから捨てる。
const HISTORY_LIMIT: usize = 100;

/// 利用者に知らせること。
#[derive(Clone, Debug)]
pub struct Notice {
    kind: NotificationType,
    title: Option<SharedString>,
    message: SharedString,
    action: Option<NoticeAction>,
}

/// 知らせに付けるボタン。
#[derive(Clone)]
pub struct NoticeAction {
    label: SharedString,
    run: Rc<dyn Fn(&mut App)>,
}

impl NoticeAction {
    pub fn new(label: impl Into<SharedString>, run: impl Fn(&mut App) + 'static) -> Self {
        Self {
            label: label.into(),
            run: Rc::new(run),
        }
    }

    pub fn run(&self, cx: &mut App) {
        (self.run)(cx);
    }
}

impl fmt::Debug for NoticeAction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("NoticeAction").field(&self.label).finish()
    }
}

impl Notice {
    fn new(kind: NotificationType, message: impl Into<SharedString>) -> Self {
        Self {
            kind,
            title: None,
            message: message.into(),
            action: None,
        }
    }

    pub fn info(message: impl Into<SharedString>) -> Self {
        Self::new(NotificationType::Info, message)
    }

    pub fn success(message: impl Into<SharedString>) -> Self {
        Self::new(NotificationType::Success, message)
    }

    pub fn warning(message: impl Into<SharedString>) -> Self {
        Self::new(NotificationType::Warning, message)
    }

    pub fn error(message: impl Into<SharedString>) -> Self {
        Self::new(NotificationType::Error, message)
    }

    pub fn title(mut self, title: impl Into<SharedString>) -> Self {
        self.title = Some(title.into());
        self
    }

    /// ボタンを付ける。トーストは、閉じるかボタンを押すまで残る。
    pub fn action(mut self, action: NoticeAction) -> Self {
        self.action = Some(action);
        self
    }

    /// 付いているボタンの操作。
    #[cfg(test)]
    pub fn button(&self) -> Option<NoticeAction> {
        self.action.clone()
    }

    /// 「題: 本文」。題がなければ本文だけ。
    #[cfg(test)]
    pub fn text(&self) -> String {
        match &self.title {
            Some(title) => format!("{title}: {}", self.message),
            None => self.message.to_string(),
        }
    }

    /// 一覧に残さずに、トーストだけを出す。
    pub fn show_toast(&self, window: &mut Window, cx: &mut App) {
        window.push_notification(self.toast(), cx);
    }

    fn toast(&self) -> Notification {
        let toast = Notification::new()
            .with_type(self.kind)
            // 既定の右上では、通知のツールウィンドウのアイコンと、一覧の新しい行を覆ってしまう。
            .placement(Anchor::BottomRight)
            .message(self.message.clone());
        let toast = match &self.title {
            Some(title) => toast.title(title.clone()),
            None => toast,
        };
        let Some(action) = self.action.clone() else {
            return toast;
        };
        toast.action(move |_, _, cx| {
            let action = action.clone();
            Button::new("notice-action")
                .primary()
                .small()
                .label(action.label.clone())
                .on_click(cx.listener(move |toast, _, window, cx| {
                    toast.dismiss(window, cx);
                    action.run(cx);
                }))
        })
    }

    /// 種類の名前。アイコンと色だけに頼らないよう、読み上げに使う。
    fn kind_name(&self) -> &'static str {
        match self.kind {
            NotificationType::Info => tr!("情報", "Info", "정보"),
            NotificationType::Success => tr!("成功", "Success", "성공"),
            NotificationType::Warning => tr!("警告", "Warning", "경고"),
            NotificationType::Error => tr!("エラー", "Error", "오류"),
        }
    }

    fn icon(&self, cx: &App) -> Icon {
        let theme = cx.theme();
        let (icon, color) = match self.kind {
            NotificationType::Info => (IconName::Info, theme.info),
            NotificationType::Success => (IconName::CircleCheck, theme.success),
            NotificationType::Warning => (IconName::TriangleAlert, theme.warning),
            NotificationType::Error => (IconName::CircleX, theme.danger),
        };
        Icon::new(icon).small().text_color(color)
    }
}

/// 一覧の 1 件。
struct Entry {
    /// 行の `ElementId` に使う通し番号。
    id: u64,
    notice: Notice,
    /// 届いた時刻。描き直さなくても古くならないよう、「〜分前」とせずに日時で出す。
    time: SharedString,
}

/// ウィンドウに出した知らせの一覧。通知のツールウィンドウの中身になる。
#[derive(Default)]
pub struct Notifications {
    /// 新しい順。
    entries: VecDeque<Entry>,
    next_id: u64,
}

impl Notifications {
    /// `notice` をトーストで出し、一覧の先頭に足す。
    pub fn push(&mut self, notice: Notice, window: &mut Window, cx: &mut Context<Self>) {
        notice.show_toast(window, cx);
        self.entries.push_front(Entry {
            id: self.next_id,
            notice,
            time: ZonedDateTime::now()
                .strftime("%m/%d %H:%M")
                .to_string()
                .into(),
        });
        self.next_id += 1;
        self.entries.truncate(HISTORY_LIMIT);
        cx.notify();
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// 一覧を空にする。
    pub fn clear(&mut self, cx: &mut Context<Self>) {
        self.entries.clear();
        cx.notify();
    }

    fn dismiss(&mut self, id: u64, cx: &mut Context<Self>) {
        self.entries.retain(|entry| entry.id != id);
        cx.notify();
    }

    fn render_entry(entry: &Entry, cx: &Context<Self>) -> AnyElement {
        let Entry { id, notice, time } = entry;
        let id = *id;
        let title = notice.title.clone();
        let label = [
            Some(notice.kind_name()),
            title.as_deref(),
            Some(&*notice.message),
            Some(&**time),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" ");
        h_flex()
            .id(("notification", id))
            .role(Role::ListItem)
            .test_support()
            .aria_label(label)
            .items_start()
            .gap_2()
            .px_3()
            .py_2()
            .border_b_1()
            .border_color(cx.theme().border)
            .text_sm()
            .child(div().flex_none().pt_0p5().child(notice.icon(cx)))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_0p5()
                    .when_some(title, |this, title| {
                        this.child(div().font_semibold().child(title))
                    })
                    .child(div().child(notice.message.clone()))
                    .when_some(notice.action.clone(), |this, action| {
                        this.child(
                            h_flex().py_1().child(
                                Button::new("notice-action")
                                    .small()
                                    .label(action.label.clone())
                                    .on_click(move |_, _, cx| action.run(cx)),
                            ),
                        )
                    })
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(time.clone()),
                    ),
            )
            .child(
                Button::new("dismiss")
                    .ghost()
                    .xsmall()
                    .icon(IconName::Close)
                    .tooltip(tr!(
                        "この通知を消去",
                        "Dismiss this notification",
                        "이 알림 지우기"
                    ))
                    .on_click(cx.listener(move |this, _, _, cx| this.dismiss(id, cx))),
            )
            .into_any_element()
    }
}

impl Render for Notifications {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.entries.is_empty() {
            return v_flex()
                .size_full()
                .items_center()
                .justify_center()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child(tr!(
                    "通知はありません",
                    "No notifications",
                    "알림이 없습니다"
                ))
                .into_any_element();
        }
        div()
            .id("notification-list")
            .role(Role::List)
            .aria_label(tr!("通知", "Notifications", "알림"))
            .size_full()
            .overflow_y_scrollbar()
            .child(
                v_flex().children(
                    self.entries
                        .iter()
                        .map(|entry| Self::render_entry(entry, cx)),
                ),
            )
            .into_any_element()
    }
}

/// `source` が発行した知らせの [`Notice::text`] を、順に記録する。
#[cfg(test)]
pub fn record_notices<T: gpui_kit::EventEmitter<Notice>>(
    source: &gpui_kit::Entity<T>,
    cx: &mut gpui_kit::TestAppContext,
) -> std::rc::Rc<std::cell::RefCell<Vec<String>>> {
    let seen = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    cx.update(|cx| {
        let seen = seen.clone();
        cx.subscribe(source, move |_, notice: &Notice, _| {
            seen.borrow_mut().push(notice.text());
        })
        .detach();
    });
    seen
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::rc::Rc;
    use std::time::Duration;

    use gpui_kit::component::WindowExt as _;
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{
        AnyWindowHandle, AppContext as _, Bounds, ElementId, Entity, TestAppContext, WindowBounds,
        WindowOptions, point, px, size,
    };
    use jiff::ZonedDateTime;

    use super::{HISTORY_LIMIT, Notice, NoticeAction, Notifications};

    async fn setup(cx: &mut TestAppContext) -> (AnyWindowHandle, Entity<Notifications>) {
        cx.update(gpui_kit::init);
        // トーストの出入りの動きは実時間で進むので、止める。
        cx.update(|cx| cx.set_reduce_motion(true));
        let (handle, notifications) = cx
            .update(|cx| {
                gpui_kit::open_window(
                    WindowOptions {
                        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                            point(px(0.), px(0.)),
                            size(px(900.), px(600.)),
                        ))),
                        ..Default::default()
                    },
                    cx,
                    |_, cx| cx.new(|_| Notifications::default()),
                )
            })
            .await
            .expect("open test window");
        (handle, notifications)
    }

    fn push(
        cx: &mut TestAppContext,
        handle: AnyWindowHandle,
        notifications: &Entity<Notifications>,
        notice: Notice,
    ) {
        cx.update_window(handle, |_, window, cx| {
            notifications.update(cx, |notifications, cx| {
                notifications.push(notice, window, cx);
            });
        })
        .unwrap();
        cx.run_until_parked();
    }

    fn row(id: u64) -> ElementId {
        ("notification", id).into()
    }

    /// 行のラベル。行がなければ `None`。
    fn label(cx: &mut TestAppContext, handle: AnyWindowHandle, id: u64) -> Option<String> {
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window
                .try_find(row(id))
                .and_then(|element| element.label().map(str::to_owned))
        })
        .unwrap()
    }

    fn row_top(cx: &mut TestAppContext, handle: AnyWindowHandle, id: u64) -> gpui_kit::Pixels {
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.find(row(id)).bounds().origin.y
        })
        .unwrap()
    }

    fn toast_count(cx: &mut TestAppContext, handle: AnyWindowHandle) -> usize {
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.notifications(cx).len()
        })
        .unwrap()
    }

    fn now() -> String {
        ZonedDateTime::now().strftime("%m/%d %H:%M").to_string()
    }

    #[gpui_kit::test]
    async fn pushing_a_notice_shows_a_toast(cx: &mut TestAppContext) {
        let (handle, notifications) = setup(cx).await;

        push(cx, handle, &notifications, Notice::info("done"));

        assert_eq!(toast_count(cx, handle), 1);
    }

    #[gpui_kit::test]
    async fn rows_are_listed_newest_first_and_labelled_with_kind_title_message_and_time(
        cx: &mut TestAppContext,
    ) {
        let (handle, notifications) = setup(cx).await;
        let notices = [
            (Notice::info("one"), "情報 one"),
            (Notice::success("two"), "成功 two"),
            (Notice::warning("three"), "警告 three"),
            (Notice::error("four").title("head"), "エラー head four"),
        ];

        let before = now();
        for (notice, _) in &notices {
            push(cx, handle, &notifications, notice.clone());
        }
        let after = now();

        for (id, (_, text)) in (0..).zip(&notices) {
            let label = label(cx, handle, id).expect("row");
            assert!(
                [&before, &after]
                    .iter()
                    .any(|time| label == format!("{text} {time}")),
                "{label}"
            );
        }
        for id in 1..4 {
            assert!(row_top(cx, handle, id) < row_top(cx, handle, id - 1));
        }
    }

    #[gpui_kit::test]
    async fn the_oldest_notice_is_dropped_beyond_the_history_limit(cx: &mut TestAppContext) {
        let (handle, notifications) = setup(cx).await;

        for number in 0..=HISTORY_LIMIT {
            push(cx, handle, &notifications, Notice::info(number.to_string()));
        }

        cx.read(|cx| {
            let entries = &notifications.read(cx).entries;
            assert_eq!(entries.len(), HISTORY_LIMIT);
            assert_eq!(entries.front().unwrap().notice.text(), "100");
            assert_eq!(entries.back().unwrap().notice.text(), "1");
        });
    }

    #[gpui_kit::test]
    async fn dismiss_removes_only_that_notice(cx: &mut TestAppContext) {
        let (handle, notifications) = setup(cx).await;
        for message in ["one", "two", "three"] {
            push(cx, handle, &notifications, Notice::info(message));
        }

        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.within(row(1)).click("dismiss", cx);
        })
        .unwrap();
        cx.run_until_parked();

        assert_eq!(label(cx, handle, 1), None);
        assert!(label(cx, handle, 0).is_some());
        assert!(label(cx, handle, 2).is_some());
    }

    #[gpui_kit::test]
    async fn the_button_of_a_notice_runs_from_both_the_toast_and_the_list(cx: &mut TestAppContext) {
        let (handle, notifications) = setup(cx).await;
        let runs = Rc::new(Cell::new(0));
        let action = NoticeAction::new("やる", {
            let runs = runs.clone();
            move |_| runs.set(runs.get() + 1)
        });
        push(
            cx,
            handle,
            &notifications,
            Notice::info("done").action(action),
        );
        // ボタンのあるトーストは、時間が経っても消えない。
        cx.executor().advance_clock(Duration::from_secs(60));
        cx.run_until_parked();
        assert_eq!(toast_count(cx, handle), 1);

        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.within("notification").click("notice-action", cx);
        })
        .unwrap();
        cx.run_until_parked();
        assert_eq!(runs.get(), 1);
        cx.executor().advance_clock(Duration::from_secs(1));
        cx.run_until_parked();
        assert_eq!(toast_count(cx, handle), 0);

        // 一覧の行は残り、そのボタンも押せる。
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.within(row(0)).click("notice-action", cx);
        })
        .unwrap();
        cx.run_until_parked();
        assert_eq!(runs.get(), 2);
        assert!(label(cx, handle, 0).is_some());
    }
}
