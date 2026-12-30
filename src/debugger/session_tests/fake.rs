use std::cell::RefCell;
use std::rc::Rc;

use gpui_kit::{AppContext as _, TestAppContext};
use serde_json::json;

use super::{plan, project};
use crate::debugger::session::{Session, SessionEvent};
use crate::test_wait::wait_until;

/// 入口で止まったと知らせるアダプタの、停止の知らせの数と、止まっているスレッドの理由。
fn stop_at_entry(
    cx: &mut TestAppContext,
    passing_stops: &'static [&'static str],
) -> (usize, Vec<Option<String>>) {
    let (_temp, source) = project("main.rs", "a = 1\n");
    let mut plan = plan("fake", &source, None, &[("program", "main.rs")]);
    plan.arguments = json!({ "stopAtEntry": true });
    plan.passing_stops = passing_stops;
    let session = cx.update(|cx| cx.new(|cx| Session::start(plan, [].into(), cx)));
    let seen = Rc::new(RefCell::new((0, false)));
    cx.update(|cx| {
        let seen = seen.clone();
        cx.subscribe(&session, move |_, event: &SessionEvent, _| match event {
            SessionEvent::Stopped(_) => seen.borrow_mut().0 += 1,
            SessionEvent::Output { .. } => seen.borrow_mut().1 = true,
            SessionEvent::Ended => {}
        })
        .detach();
    });
    // 停止の後に来る出力まで待つ。
    wait_until(cx, |_| seen.borrow().1);
    let stops = session.read_with(cx, |session, _| {
        let threads = session.threads();
        threads
            .map(|(_, thread)| thread.stop.as_ref().map(|stop| stop.reason.clone()))
            .collect()
    });
    let count = seen.borrow().0;
    (count, stops)
}

#[gpui_kit::test]
fn only_the_stops_the_adapter_passes_by_itself_are_ignored(cx: &mut TestAppContext) {
    // 本当に入口で止まっているプログラムは、再開できるように見せる。
    assert_eq!(stop_at_entry(cx, &[]), (1, vec![Some("entry".into())]));
    assert_eq!(stop_at_entry(cx, &["entry"]), (0, vec![None]));
}
