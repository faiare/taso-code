//! 起動したアプリの RSS と CPU の退行テスト。`cargo perf` で実行する。
//!
//! 最適化したビルドのアプリを、gpui-kit の driver で実際のウィンドウのまま操作し、外から OS に
//! 尋ねて測る（ウィンドウは出るが、前面には出ず、フォーカスも奪わない）。
//!
//! - CPU は時間ではなく命令数で比べる。ほかのプロセスの負荷でほとんど変わらないので、上限を
//!   実測の近くに置ける。
//! - 起動は 2 回だけにして、1 つのアプリを続けて操作しながら段階ごとに測る。
//! - 上限を超えたら、一度だけ初めから測り直す。続けて超えた段階だけを退行とみなす。

// メモリと命令数の読み取りに、macOS の仕組みを使う。
#![cfg(target_os = "macos")]

mod app;
mod fixture;

use std::fs;
use std::time::Duration;

use app::{App, Usage};
use fixture::Fixture;

/// 1 つの段階の上限。Apple M5・macOS 27 での実測の最大に、余裕を足して決めた。
struct Budget {
    step: &'static str,
    /// 段階の間に実行してよい命令数（100 万）。
    minstr: f64,
    /// 段階が終わったときの RSS（MB）。
    rss_mb: f64,
}

const fn budget(step: &'static str, minstr: f64, rss_mb: f64) -> Budget {
    Budget {
        step,
        minstr,
        rss_mb,
    }
}

const BUDGETS: &[Budget] = &[
    budget("welcome", 1200., 97.),
    budget("welcome-idle", 5., 97.),
    budget("project", 1100., 104.),
    budget("project-idle", 5., 104.),
    budget("expand-directory", 200., 108.),
    // ウィンドウが隠れているときの方が多い（driver が操作のたびに全体を描き直すため）。
    budget("scroll-tree", 1250., 109.),
    budget("scroll-log", 1250., 109.),
    budget("outside-changes", 1100., 112.),
    budget("large-file", 2_250., 148.),
    budget("type", 2_050., 155.),
    budget("editor-idle", 40., 155.),
    budget("open-close-tabs", 3500., 155.),
    budget("terminal-output", 4600., 158.),
    budget("final-idle", 5., 158.),
];

/// 同じ操作を繰り返したときに増えてよい RSS（MB）。
const LEAK_MB: f64 = 3.;

/// 大きいファイルの開閉を繰り返したときに増えてよい RSS（MB）。漏れなくても数 MB は揺れ、漏れれば
/// 100 MB ほど増える。
const LARGE_LEAK_MB: f64 = 30.;

/// アイドルを測る 1 区間の長さ。
const IDLE: Duration = Duration::from_secs(1);

/// 段階ごとの測定の結果。
struct Report {
    /// 上限を超えた段階と、その説明。
    exceeded: Vec<(&'static str, String)>,
}

impl Report {
    /// `action` を実行し、落ち着くまでに使った命令数と、その時点の RSS を上限と比べる。
    fn measure(&mut self, step: &'static str, app: &mut App, action: impl FnOnce(&mut App)) {
        let before = app.usage();
        action(app);
        app.settle();
        let usage = app.usage();
        self.record(step, usage.instructions - before.instructions, usage);
    }

    /// 何もせずに [`IDLE`] だけ待つ間を比べる。続く消費だけを見たいので、2 区間測って少ない方を
    /// 使い、たまたま入った一度きりの描き直しは数えない。
    fn measure_idle(&mut self, step: &'static str, app: &App) {
        let instructions = [(); 2]
            .map(|()| {
                let before = app.usage().instructions;
                std::thread::sleep(IDLE);
                app.usage().instructions - before
            })
            .into_iter()
            .min()
            .unwrap_or_default();
        self.record(step, instructions, app.usage());
    }

    fn record(&mut self, step: &'static str, instructions: u64, usage: Usage) {
        let budget = BUDGETS
            .iter()
            .find(|budget| budget.step == step)
            .expect("a budget for the step");
        let minstr = millions(instructions);
        let rss_mb = megabytes(usage.resident_bytes);
        println!(
            "{step:<18} {minstr:>8.1} / {:>6.0} Minstr   RSS {rss_mb:>6.1} / {:>4.0} MB",
            budget.minstr, budget.rss_mb
        );
        if minstr > budget.minstr {
            self.exceeded
                .push((step, format!("CPU {minstr:.1} > {} Minstr", budget.minstr)));
        }
        if rss_mb > budget.rss_mb {
            self.exceeded
                .push((step, format!("RSS {rss_mb:.1} > {} MB", budget.rss_mb)));
        }
    }

    /// 同じ操作を繰り返す前と後の RSS を比べ、`limit` MB より増えていれば、リークとみなす。
    fn record_growth(&mut self, step: &'static str, before: Usage, after: Usage, limit: f64) {
        let grown = megabytes(after.resident_bytes) - megabytes(before.resident_bytes);
        println!("{step:<18} RSS {grown:+.1} / {limit} MB (growth)");
        if grown > limit {
            self.exceeded
                .push((step, format!("RSS grew by {grown:.1} > {limit} MB")));
        }
    }
}

#[expect(clippy::cast_precision_loss)]
fn millions(count: u64) -> f64 {
    count as f64 / 1e6
}

#[expect(clippy::cast_precision_loss)]
fn megabytes(bytes: u64) -> f64 {
    bytes as f64 / (1024. * 1024.)
}

fn measure_welcome(fixture: &Fixture, report: &mut Report) {
    let app = App::launch(&fixture.home(), None);
    let usage = app.usage();
    report.record("welcome", usage.instructions, usage);
    report.measure_idle("welcome-idle", &app);
}

fn measure_project(fixture: &Fixture, report: &mut Report) {
    let project = fixture.project();
    let click = |name: &str| format!("click id:\"{}\"", project.join(name).display());
    let mut app = App::launch(&fixture.home(), Some(&project));
    let usage = app.usage();
    report.record("project", usage.instructions, usage);
    report.measure_idle("project-idle", &app);

    report.measure("expand-directory", &mut app, |app| {
        app.run(&click("many"));
    });
    report.measure("scroll-tree", &mut app, |app| {
        app.repeat(20, "scroll 150 250 0 -400");
    });
    report.measure("scroll-log", &mut app, |app| {
        app.repeat(20, "scroll 600 700 0 -200");
    });
    // 見えているディレクトリに、ほかのアプリが大量のファイルを作る。
    report.measure("outside-changes", &mut app, |_| {
        for ix in 0..3_000 {
            fs::write(project.join(format!("many/new-{ix}")), "").expect("create a file");
        }
    });
    app.run("scroll 150 250 0 1000000");
    app.run(&click("many"));
    app.settle();

    report.measure("large-file", &mut app, |app| {
        app.run(&click("large.ini"));
        app.wait_for("label:large.ini role:tab");
        app.repeat(20, "scroll 700 250 0 -400");
    });
    app.run("click 700 250");
    // 自動保存と、それに続く Git の読み直しまで測る。待たないと、含んだり含まなかったりして揺れる。
    let edited = project.join("large.ini");
    let before = fs::read(&edited).expect("read the file");
    report.measure("type", &mut app, |app| {
        app.repeat(20, "type a");
        app::wait_until("the edit is saved", || {
            fs::read(&edited).is_ok_and(|saved| saved != before)
        });
    });
    // カーソルの点滅の分だけ描き直す。
    report.measure_idle("editor-idle", &app);

    let open_and_close = |app: &mut App, name: &str, count: usize| {
        for _ in 0..count {
            app.run(&click(name));
            app.wait_for(&format!("label:{name} role:tab"));
            app.run("click 700 250");
            app.run("key secondary-w");
        }
    };
    // 1 巡目は、フォントや構文などの使い回すものが載る分を含むので、増え方は 2 巡目で見る。
    open_and_close(&mut app, "small.ini", 10);
    app.settle();
    let warm = app.usage();
    report.measure("open-close-tabs", &mut app, |app| {
        open_and_close(app, "small.ini", 10);
    });
    report.record_growth("open-close-tabs", warm, app.usage(), LEAK_MB);

    // driver のウィンドウはアクティブにならず、GPUI はフォーカスを失ったことを知らせないので、
    // エディタが残っていると点滅し続ける。最後のアイドルに混ざらないよう、保存して閉じる。
    app.run("key secondary-s");
    app.settle();
    app.run("key secondary-w");
    app.run("click id:toggle within=terminal");
    app.settle();
    report.measure("terminal-output", &mut app, |app| {
        let done = fixture.home().join("done");
        app.run(&format!("type seq 1 300000; touch '{}'", done.display()));
        app.run("key enter");
        app::wait_until("the shell finishes", || done.exists());
    });
    report.measure_idle("final-idle", &app);

    // 閉じたエディタが残れば、大きいファイルでは 1 回で 20 MB ほど増える。ほかの段階の RSS に
    // 混ざらないよう、最後に行う。
    open_and_close(&mut app, "large.ini", 2);
    app.settle();
    let warm = app.usage();
    open_and_close(&mut app, "large.ini", 5);
    app.settle();
    report.record_growth("open-close-large", warm, app.usage(), LARGE_LEAK_MB);

    if !app.is_visible() {
        println!("注意: ウィンドウが隠れているので、CPU は見えているときと違う値になります");
    }
}

fn measure_all() -> Report {
    let fixture = Fixture::new();
    let mut report = Report {
        exceeded: Vec::new(),
    };
    measure_welcome(&fixture, &mut report);
    measure_project(&fixture, &mut report);
    report
}

#[test]
fn rss_and_cpu_stay_within_the_budgets() {
    let first = measure_all();
    if first.exceeded.is_empty() {
        return;
    }
    println!("上限を超えたので、測り直します: {:?}", first.exceeded);
    let second = measure_all();
    let regressions: Vec<_> = second
        .exceeded
        .iter()
        .filter(|(step, _)| first.exceeded.iter().any(|(other, _)| other == step))
        .collect();
    assert!(regressions.is_empty(), "退行: {regressions:#?}");
}
