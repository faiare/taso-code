//! テストの実行。頼まれた範囲をコマンドにして、利用者のシェルで動かし、結果を読む。
//!
//! 動かすのは 1 度に 1 つで、動いている間に頼まれたら、止め終わってから始める。範囲にいくつもの道具が
//! 入るときは、順に動かす。

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, bail};
use gpui_kit::{App, AppContext as _, Context, Entity, EventEmitter, Subscription, Task, Window};

use super::containers;
use super::frameworks::{self, Case, Framework, Location, Report, Request, Scope, Status, TestRef};
use super::places::{self, Choice, Place, TestPlaceStore, TestPlaces};
use super::plain_text;
use super::tree::{CaseId, Tree};
use crate::exclusions::{ExcludedDirs, Exclusions};
use crate::file_ops::display_name;
use crate::file_types;
use crate::localization::{tr, tr_format};
use crate::notifications::{Notice, NoticeAction};
use crate::path_location::PathLocation;
use crate::run_configurations::{RunConfiguration, RunConfigurationId};
use crate::shutdown::{self, Shutdown};
use crate::terminal::{Exit, Program, TerminalEvent, TerminalKind, TerminalView};

/// 途中の結果を読む間隔。
const READ_INTERVAL: Duration = Duration::from_millis(300);

/// コマンドの長さの上限。Linux は、1 つの引数を 128KiB までしか受け取らない。
const MAX_COMMAND: usize = 100 * 1024;

/// 結果のファイルの大きさの上限。
const MAX_REPORT: u64 = 64 * 1024 * 1024;

/// テストのデバッグの番号。利用者の構成の番号は 0 から増えるので、重ならない。
const DEBUG_ID: RunConfigurationId = RunConfigurationId::MAX;

/// 動かすもの。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    /// プロジェクトのすべて。
    All,
    File(PathBuf),
    /// 1 から数えた行を囲む、いちばん内側のもの。なければ、ファイルのすべて。
    Line(PathBuf, u32),
    /// 前の実行で失敗したもの。
    Failed,
}

pub enum TestRunsEvent {
    Started,
    /// 選んだテストの行を見せる。
    Show(Location),
    /// 出力の中のパスを見せる。
    ShowPath(PathLocation),
    /// この構成でデバッグを始める。
    Debug(Box<RunConfiguration>),
    /// 動かす場所を変えたので、もう一度始める。
    Again {
        target: Target,
        debug: bool,
    },
}

impl EventEmitter<TestRunsEvent> for TestRuns {}
impl EventEmitter<Notice> for TestRuns {}

pub struct TestRuns {
    shell: Program,
    root: PathBuf,
    /// 信頼したプロジェクトか。制限モードでは何も実行しない。
    trusted: bool,
    exclusions: Entity<Exclusions>,
    /// 前のものが止まるのを待って、次に動かすものを決めている処理。
    preparing: Option<Task<()>>,
    run: Option<Run>,
    /// デバッグする構成を決めている処理。
    debugging: Option<Task<()>>,
    /// 選んだテストの行を探している処理。
    locating: Option<Task<()>>,
}

/// 1 回の実行。
struct Run {
    target: Target,
    steps: Vec<Step>,
    tree: Tree,
    stopped: bool,
    started: Instant,
    elapsed: Option<Duration>,
    _reports: ReportDir,
}

/// 1 つの道具で動かす分。
struct Step {
    title: String,
    framework: &'static dyn Framework,
    request: Arc<Request>,
    command: String,
    output: Option<(Entity<TerminalView>, [Subscription; 2])>,
    report: Report,
    /// 結果を読んでいるか、次に読むのを待っている処理。
    reading: Option<Task<()>>,
    /// 読んでいる間に、次の出力があった。読み終えたら、もう一度読む。
    is_stale: bool,
    /// 終わって、結果も読み終えた。
    done: bool,
}

/// これから動かすもの。
struct Planned {
    framework: &'static dyn Framework,
    request: Request,
    command: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RunStatus {
    Preparing,
    Running,
    Stopped,
    /// 終わった。失敗したテストの有無は、結果の数で分かる。
    Finished,
    /// 終わったが、結果が 1 つもない。
    NoResults,
}

impl TestRuns {
    pub fn new(
        shell: Program,
        root: PathBuf,
        trusted: bool,
        exclusions: Entity<Exclusions>,
    ) -> Self {
        Self {
            shell,
            root,
            trusted,
            exclusions,
            preparing: None,
            run: None,
            debugging: None,
            locating: None,
        }
    }

    /// 信頼が変わったことを伝える。信頼を取り消したら、動いているものを止める。
    pub fn set_trusted(&mut self, trusted: bool, cx: &mut Context<Self>) {
        self.trusted = trusted;
        if !trusted {
            self.stop(cx);
        }
    }

    /// 動かしてよければ `true`。だめなら、理由を知らせる。
    pub fn allows_running(&self, cx: &mut Context<Self>) -> bool {
        if !self.trusted {
            cx.emit(Notice::warning(tr!(
                "制限モードではテストを実行できません。実行するには、プロジェクトを信頼してください。",
                "Tests can't be run in restricted mode. Trust the project to run them.",
                "제한 모드에서는 테스트를 실행할 수 없습니다. 실행하려면 프로젝트를 신뢰하세요."
            )));
        }
        self.trusted
    }

    /// まだ何も動かしていなければ `None`。
    pub fn status(&self) -> Option<RunStatus> {
        if self.preparing.is_some() {
            return Some(RunStatus::Preparing);
        }
        let run = self.run.as_ref()?;
        Some(if run.elapsed.is_none() {
            RunStatus::Running
        } else if run.stopped {
            RunStatus::Stopped
        } else if run.tree.counts.total() == 0 {
            RunStatus::NoResults
        } else {
            RunStatus::Finished
        })
    }

    pub fn is_running(&self) -> bool {
        matches!(
            self.status(),
            Some(RunStatus::Preparing | RunStatus::Running)
        )
    }

    pub fn tree(&self) -> Option<&Tree> {
        self.run.as_ref().map(|run| &run.tree)
    }

    pub fn elapsed(&self) -> Option<Duration> {
        self.run.as_ref()?.elapsed
    }

    pub fn case(&self, id: CaseId) -> Option<&Case> {
        let step = self.run.as_ref()?.steps.get(id.step)?;
        step.report.cases.get(id.case)
    }

    /// `step` 番目の道具の出力。`None` なら、最後に動かしたもの。
    pub fn output(&self, step: Option<usize>) -> Option<&Entity<TerminalView>> {
        let steps = &self.run.as_ref()?.steps;
        let shown = match step {
            Some(ix) => steps.get(ix)?.output.as_ref(),
            None => steps.iter().rev().find_map(|step| step.output.as_ref()),
        };
        shown.map(|(view, _)| view)
    }

    pub fn has_failures(&self) -> bool {
        self.tree().is_some_and(|tree| tree.counts.failed > 0)
    }

    /// 失敗したテストがないのに、コマンドがエラーで終わったか（一部のビルドの失敗など）。
    pub fn has_other_errors(&self, cx: &App) -> bool {
        let steps = self.run.iter().flat_map(|run| &run.steps);
        !self.has_failures()
            && steps
                .filter_map(|step| step.output.as_ref())
                .filter_map(|(view, _)| view.read(cx).exit())
                .any(|Exit(status)| status.is_some_and(|status| !status.success()))
    }

    /// 前と同じ範囲を、もう一度動かす。
    pub fn rerun(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(run) = &self.run else {
            return;
        };
        if run.target != Target::Failed {
            let target = run.target.clone();
            self.start(target, window, cx);
            return;
        }
        // 前に選び出したものを、そのまま使う。
        let steps = run.steps.iter();
        let same = steps.map(|step| (step.framework, Request::clone(&step.request)));
        let same = same.collect();
        self.begin(Target::Failed, Plan::Chosen(same), window, cx);
    }

    /// `target` のテストを動かす。
    pub fn start(&mut self, target: Target, window: &mut Window, cx: &mut Context<Self>) {
        let plan = self.plan(&target, cx);
        self.begin(target, plan, window, cx);
    }

    fn plan(&self, target: &Target, cx: &mut Context<Self>) -> Plan {
        let language = |path: &Path| file_types::language_of(Some(&self.root), path, cx);
        match target {
            Target::All => {
                let settled = self
                    .exclusions
                    .update(cx, |exclusions, cx| exclusions.settled(cx));
                Plan::All(self.root.clone(), settled)
            }
            Target::File(path) => Plan::File {
                root: self.root.clone(),
                language: language(path),
                path: path.clone(),
                line: None,
            },
            Target::Line(path, line) => Plan::File {
                root: self.root.clone(),
                language: language(path),
                path: path.clone(),
                line: Some(*line),
            },
            Target::Failed => Plan::Chosen(self.failed()),
        }
    }

    /// 失敗したテストだけの、道具ごとの範囲。
    fn failed(&self) -> Vec<(&'static dyn Framework, Request)> {
        let steps = self.run.iter().flat_map(|run| &run.steps);
        steps
            .filter_map(|step| {
                let mut tests: Vec<TestRef> = Vec::new();
                for case in &step.report.cases {
                    if case.status == Status::Failed && !tests.contains(&case.test) {
                        tests.push(case.test.clone());
                    }
                }
                let request = Request {
                    scope: Scope::Tests(tests),
                    ..Request::clone(&step.request)
                };
                (request.scope != Scope::Tests(Vec::new())).then_some((step.framework, request))
            })
            .collect()
    }

    fn begin(&mut self, target: Target, plan: Plan, window: &mut Window, cx: &mut Context<Self>) {
        if !self.allows_running(cx) {
            return;
        }
        let stopped = self.stop_current(cx);
        let locator = self.locator(cx);
        self.preparing = Some(cx.spawn_in(window, async move |this, cx| {
            if let Some(stopped) = stopped {
                // 送り手がなくなるのは、すでに終わっていたとき。
                stopped.await.ok();
            }
            let planned = cx
                .background_spawn(async move {
                    let reports = ReportDir::new()?;
                    let (planned, unset) = plan.settle(&reports.0, &locator).await?;
                    anyhow::Ok((reports, planned, unset))
                })
                .await;
            this.update_in(cx, |this, window, cx| {
                this.preparing = None;
                // 待つ間に、信頼を取り消していたら動かさない。
                match planned {
                    Ok((reports, planned, unset)) if this.trusted => {
                        this.launch(target.clone(), reports, planned, window, cx);
                        this.suggest_containers(unset, target, false, cx);
                    }
                    Ok(_) => {}
                    Err(error) => cx.emit(cannot_run(&error)),
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn launch(
        &mut self,
        target: Target,
        reports: ReportDir,
        planned: Vec<Planned>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let steps = planned
            .into_iter()
            .map(|planned| {
                let directory = &planned.request.directory;
                let shown = directory.strip_prefix(&self.root).unwrap_or(directory);
                Step {
                    title: if shown.as_os_str().is_empty() {
                        display_name(directory)
                    } else {
                        shown.display().to_string()
                    },
                    framework: planned.framework,
                    request: Arc::new(planned.request),
                    command: planned.command,
                    output: None,
                    report: Report::default(),
                    reading: None,
                    is_stale: false,
                    done: false,
                }
            })
            .collect();
        self.run = Some(Run {
            target,
            steps,
            tree: Tree::default(),
            stopped: false,
            started: Instant::now(),
            elapsed: None,
            _reports: reports,
        });
        self.locating = None;
        cx.emit(TestRunsEvent::Started);
        self.start_next(window, cx);
    }

    /// まだ動かしていない、次の道具を動かす。残っていなければ、終わりにする。
    fn start_next(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(run) = &mut self.run else {
            return;
        };
        let next = run.steps.iter().position(|step| !step.done);
        let Some(ix) = next.filter(|_| !run.stopped) else {
            run.elapsed = Some(run.started.elapsed());
            cx.notify();
            return;
        };
        let step = &mut run.steps[ix];
        let opened = TerminalView::open(
            TerminalKind::Command,
            &self.shell.running(&step.command, Vec::new()),
            &step.request.directory,
            &self.root,
            window,
            cx,
        );
        match opened {
            Ok(view) => {
                if !step.framework.writes_report() {
                    view.update(cx, |view, _| view.keep_transcript());
                }
                let events =
                    cx.subscribe_in(
                        &view,
                        window,
                        move |this, _, event, window, cx| match event {
                            TerminalEvent::TitleChanged => {}
                            TerminalEvent::ShowPath(location) => {
                                cx.emit(TestRunsEvent::ShowPath(location.clone()));
                            }
                            TerminalEvent::Exited => this.read(ix, true, window, cx),
                        },
                    );
                let changes = cx.observe_in(&view, window, move |this, view, window, cx| {
                    if view.read(cx).exit().is_none() {
                        this.read(ix, false, window, cx);
                    }
                });
                step.output = Some((view, [events, changes]));
            }
            Err(error) => {
                step.done = true;
                run.stopped = true;
                run.elapsed = Some(run.started.elapsed());
                cx.emit(cannot_run(&error.into()));
            }
        }
        cx.notify();
    }

    /// `ix` 番目の道具の結果を読む。途中なら少し待ってから読み、終わっていれば、次の道具に進む。
    fn read(&mut self, ix: usize, is_last: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(step) = self.run.as_mut().and_then(|run| run.steps.get_mut(ix)) else {
            return;
        };
        if !is_last && step.reading.is_some() {
            step.is_stale = true;
            return;
        }
        step.is_stale = false;
        let (framework, request) = (step.framework, step.request.clone());
        let Some(view) = step.output.as_ref().map(|(view, _)| view.downgrade()) else {
            return;
        };
        step.reading = Some(cx.spawn_in(window, async move |this, cx| {
            if !is_last {
                cx.background_executor().timer(READ_INTERVAL).await;
            }
            let Ok(transcript) = view.read_with(cx, |view, _| view.transcript().to_vec()) else {
                return;
            };
            let started = Instant::now();
            let report = cx
                .background_spawn(async move {
                    let bytes = if framework.writes_report() {
                        read_report(&request.report)
                    } else {
                        return framework.read(&request, &plain_text(&transcript));
                    };
                    framework.read(&request, &String::from_utf8_lossy(&bytes))
                })
                .await;
            if !is_last {
                // 長い出力を、読んでばかりにしない。
                let rest = started.elapsed() * 4;
                cx.background_executor().timer(rest).await;
            }
            this.update_in(cx, |this, window, cx| {
                let Some(run) = &mut this.run else {
                    return;
                };
                let Some(step) = run.steps.get_mut(ix) else {
                    return;
                };
                step.reading = None;
                let is_stale = step.is_stale;
                let has_changed = step.report != report;
                step.report = report;
                step.done = is_last;
                if has_changed {
                    let titled = run.steps.len() > 1;
                    let steps = run.steps.iter();
                    run.tree =
                        Tree::new(steps.map(|step| (titled.then_some(&*step.title), &step.report)));
                    cx.notify();
                }
                if is_last {
                    this.start_next(window, cx);
                } else if is_stale {
                    this.read(ix, false, window, cx);
                }
            })
            .ok();
        }));
    }

    /// 止める。それまでの結果と出力は残す。
    pub fn stop(&mut self, cx: &mut Context<Self>) {
        self.preparing = None;
        self.debugging = None;
        self.stop_current(cx);
        cx.notify();
    }

    /// 動いているものがあれば止め、止め終わるのを待つ受け手を返す。
    fn stop_current(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Option<futures::channel::oneshot::Receiver<()>> {
        let run = self.run.as_mut().filter(|run| run.elapsed.is_none())?;
        run.stopped = true;
        let step = run.steps.iter().rev().find(|step| step.output.is_some())?;
        let (view, _) = step.output.as_ref()?;
        Some(view.read(cx).stop())
    }

    /// `target` のテストを、デバッグする構成にして知らせる。
    pub fn debug(&mut self, target: &Target, window: &mut Window, cx: &mut Context<Self>) {
        if !self.allows_running(cx) {
            return;
        }
        let name = match target {
            Target::File(path) | Target::Line(path, _) => display_name(path),
            Target::All | Target::Failed => tr!("テスト", "Tests", "테스트").to_owned(),
        };
        let plan = self.plan(target, cx);
        let locator = self.locator(cx);
        let configuration = cx.background_spawn(async move {
            let scratch = ReportDir::new()?;
            let (mut chosen, unset) = plan.choose(&scratch.0, &locator).await?;
            let (Some((framework, request)), true) = (chosen.pop(), chosen.is_empty()) else {
                bail!(tr!(
                    "デバッグできるのは、1 つのファイルの中のテストです",
                    "Only tests in a single file can be debugged",
                    "한 파일 안의 테스트만 디버그할 수 있습니다"
                ));
            };
            let name = match &request.scope {
                Scope::Tests(tests) => tests.first().and_then(|test| test.path.last().cloned()),
                Scope::Project | Scope::File(_) => None,
            }
            .unwrap_or(name);
            let container = request.container.as_ref();
            let environment = container.map_or_default(|it| it.environment().to_vec());
            let configuration = RunConfiguration {
                id: DEBUG_ID,
                name,
                command: String::new(),
                debug: Some(framework.debug(&request)?),
                directory: request
                    .directory
                    .into_os_string()
                    .into_string()
                    .ok()
                    .context(tr!(
                        "ディレクトリの名前を読めません",
                        "The directory name can't be read",
                        "디렉터리 이름을 읽을 수 없습니다"
                    ))?,
                environment,
            };
            Ok((configuration, unset))
        });
        let target = target.clone();
        self.debugging = Some(cx.spawn_in(window, async move |this, cx| {
            let configuration = configuration.await;
            this.update(cx, |this, cx| match configuration {
                Ok((configuration, unset)) => {
                    cx.emit(TestRunsEvent::Debug(Box::new(configuration)));
                    this.suggest_containers(unset, target, true, cx);
                }
                Err(error) => cx.emit(Notice::error(format!("{error:#}")).title(tr!(
                    "テストをデバッグできません",
                    "Couldn't debug the tests",
                    "테스트를 디버그할 수 없습니다"
                ))),
            })
            .ok();
        }));
    }

    // 動かす場所

    fn places(&self, cx: &App) -> TestPlaces {
        TestPlaceStore::get(&self.root, cx)
            .cloned()
            .unwrap_or_default()
    }

    fn locator(&self, cx: &App) -> Locator {
        Locator {
            root: self.root.clone(),
            places: self.places(cx),
            shell: self.shell.clone(),
            shutdown: shutdown::of(cx),
        }
    }

    /// 選んでいるコンテナの名前。どこも手元なら `None`。
    pub fn place_name(&self, cx: &App) -> Option<String> {
        let places = TestPlaceStore::get(&self.root, cx)?;
        let names = places.container_names();
        (!names.is_empty()).then(|| names.join(", "))
    }

    /// `directory` のテストを動かす場所として選んだもの。
    pub fn place_of(&self, directory: &str, cx: &App) -> Place {
        let places = TestPlaceStore::get(&self.root, cx);
        let chosen = places.and_then(|places| places.get(directory));
        chosen.cloned().unwrap_or(Place::Local)
    }

    /// `directory` のテストを動かす場所を選ぶ。次に動かすときから使う。
    pub fn choose_place(&mut self, directory: String, place: Place, cx: &mut Context<Self>) {
        let mut places = self.places(cx);
        places.set(directory, place);
        TestPlaceStore::record(self.root.clone(), places, cx);
        cx.notify();
    }

    /// コンテナでも動かせるディレクトリを探す。
    pub fn find_choices(&self, cx: &mut Context<Self>) -> Task<Vec<Choice>> {
        let excluded = self
            .exclusions
            .update(cx, |exclusions, cx| exclusions.settled(cx));
        let root = self.root.clone();
        cx.background_spawn(async move { places::choices(&root, &excluded.await) })
    }

    /// 場所を選ばずに手元で動かした `unset` は、コンテナでも動かせることを 1 度だけ知らせる。
    fn suggest_containers(
        &mut self,
        mut unset: Vec<Choice>,
        target: Target,
        debug: bool,
        cx: &mut Context<Self>,
    ) {
        // 動かす用意の間に、利用者が選んでいるかもしれない。
        let places = self.places(cx);
        unset.retain(|choice| places.get(&choice.directory).is_none());
        for choice in &unset {
            self.choose_place(choice.directory.clone(), Place::Local, cx);
        }
        let mut names: Vec<&str> = Vec::new();
        for container in unset.iter().flat_map(|choice| &choice.containers) {
            if !names.contains(&&*container.name) {
                names.push(&container.name);
            }
        }
        if names.is_empty() {
            return;
        }
        let names = names.join(", ");
        let mut notice = Notice::info(tr_format!(
            "手元で動かしました。コンテナ（{names}）でも動かせます。場所は、テストのツールウィンドウの上で選べます。",
            "The tests ran on this machine. They can also run in a container ({names}). Choose where at the top of the Tests tool window.",
            "이 컴퓨터에서 실행했습니다. 컨테이너({names})에서도 실행할 수 있습니다. 위치는 테스트 도구 창 위쪽에서 선택할 수 있습니다."
        ));
        if let [choice] = &unset[..]
            && let [container] = &choice.containers[..]
        {
            let (directory, place) = (choice.directory.clone(), Place::of(container));
            let name = &container.name;
            let label = tr_format!("{name} で動かす", "Run in {name}", "{name}에서 실행");
            let this = cx.entity().downgrade();
            notice = notice.action(NoticeAction::new(label, move |cx| {
                let (directory, place) = (directory.clone(), place.clone());
                let target = target.clone();
                this.update(cx, |this, cx| {
                    this.choose_place(directory, place, cx);
                    cx.emit(TestRunsEvent::Again { target, debug });
                })
                .ok();
            }));
        }
        cx.emit(notice);
    }

    /// `id` のテストの行を見せる。失敗していれば失敗した行、なければ書いた所。
    pub fn show(&mut self, id: CaseId, cx: &mut Context<Self>) {
        self.locating = None;
        let Some(step) = self.run.as_ref().and_then(|run| run.steps.get(id.step)) else {
            return;
        };
        let Some(case) = step.report.cases.get(id.case) else {
            return;
        };
        if let Some(at) = &case.at {
            cx.emit(TestRunsEvent::Show(at.clone()));
            return;
        }
        let (framework, test) = (step.framework, case.test.clone());
        let found = cx.background_spawn(async move { framework.locate(&test) });
        self.locating = Some(cx.spawn(async move |this, cx| {
            let found = found.await;
            this.update(cx, |_, cx| match found {
                Some(at) => cx.emit(TestRunsEvent::Show(at)),
                None => cx.emit(Notice::info(tr!(
                    "このテストを書いた行が見つかりません",
                    "Couldn't find where this test is written",
                    "이 테스트가 작성된 줄을 찾을 수 없습니다"
                ))),
            })
            .ok();
        }));
    }
}

fn cannot_run(error: &anyhow::Error) -> Notice {
    Notice::error(format!("{error:#}")).title(tr!(
        "テストを実行できません",
        "Couldn't run the tests",
        "테스트를 실행할 수 없습니다"
    ))
}

fn read_report(path: &Path) -> Vec<u8> {
    let is_readable = fs::metadata(path).is_ok_and(|it| it.is_file() && it.len() <= MAX_REPORT);
    if is_readable {
        fs::read(path).unwrap_or_default()
    } else {
        Vec::new()
    }
}

/// 範囲の決め方。ディスクを読むので、バックグラウンドで決める。
enum Plan {
    All(PathBuf, Task<ExcludedDirs>),
    File {
        root: PathBuf,
        language: &'static str,
        path: PathBuf,
        line: Option<u32>,
    },
    Chosen(Chosen),
}

type Chosen = Vec<(&'static dyn Framework, Request)>;

/// 動かす場所を決めるもの。
struct Locator {
    root: PathBuf,
    places: TestPlaces,
    shell: Program,
    shutdown: Shutdown,
}

impl Locator {
    /// `request` を動かす場所を、選んであるものにする。選んでいなければ手元にし、候補のコンテナが
    /// あれば返す。`docker` の答えは、`scratch` のディレクトリに置く。
    async fn place(
        &self,
        framework: &dyn Framework,
        request: &mut Request,
        scratch: &Path,
    ) -> Result<Option<Choice>> {
        // 前に動かしたときのものは、もう変わっているかもしれない。
        request.container = None;
        let directory = &request.directory;
        let Some(key) = places::key(&self.root, directory) else {
            return Ok(None);
        };
        let chosen = self.places.get(&key);
        if chosen == Some(&Place::Local) {
            return Ok(None);
        }
        let Some(found) = framework.containers(&self.root, directory) else {
            return Ok(None);
        };
        let Some(place) = chosen else {
            return Ok((!found.is_empty()).then_some(Choice {
                directory: key,
                containers: found,
            }));
        };
        let Some(container) = found.into_iter().find(|it| place.is(it)) else {
            let Place::Container { name, .. } = place else {
                return Ok(None);
            };
            bail!(tr_format!(
                "選んだコンテナ「{name}」が、Compose のファイルに見つかりません。テストのツールウィンドウの上で、動かす場所を選び直してください。",
                "The chosen container “{name}” is no longer in the Compose files. Choose where to run the tests at the top of the Tests tool window.",
                "선택한 컨테이너 ‘{name}’을(를) Compose 파일에서 찾을 수 없습니다. 테스트 도구 창 위쪽에서 실행할 위치를 다시 선택하세요."
            ));
        };
        fs::create_dir(scratch)?;
        let shutdown = self.shutdown.clone();
        let connected =
            containers::connect(container, directory, &self.shell, scratch, shutdown).await;
        // 環境変数の値などが入っているので、すぐに消す。
        fs::remove_dir_all(scratch).ok();
        request.container = Some(Arc::new(connected?));
        Ok(None)
    }
}

impl Plan {
    /// 道具ごとの範囲と、コンテナでも動かせるのに場所を選んでいないもの。結果は `reports` に書かせる。
    async fn choose(self, reports: &Path, locator: &Locator) -> Result<(Chosen, Vec<Choice>)> {
        let mut chosen = match self {
            Self::Chosen(chosen) => chosen,
            Self::All(root, excluded) => {
                let found = frameworks::projects(&root, &excluded.await);
                if found.is_empty() {
                    bail!(tr!(
                        "動かせるテストが見つかりません。Cargo.toml、vendor/bin の phpunit か pest、vitest か jest を使う package.json を探しました。",
                        "No runnable tests were found. Looked for Cargo.toml, phpunit or pest in vendor/bin, and package.json that uses vitest or jest.",
                        "실행할 수 있는 테스트를 찾을 수 없습니다. Cargo.toml, vendor/bin의 phpunit 또는 pest, vitest나 jest를 사용하는 package.json을 찾았습니다."
                    ));
                }
                let whole = |(framework, directory)| {
                    let request = Request {
                        directory,
                        scope: Scope::Project,
                        report: PathBuf::new(),
                        container: None,
                    };
                    (framework, request)
                };
                found.into_iter().map(whole).collect()
            }
            Self::File {
                root,
                language,
                path,
                line,
            } => {
                let framework = frameworks::for_language(language).context(tr!(
                    "この種類のファイルのテストは動かせません",
                    "Tests in this type of file can't be run",
                    "이 유형의 파일에 있는 테스트는 실행할 수 없습니다"
                ))?;
                let directory = frameworks::directory_of(framework, &root, &path)?;
                let scope = match line {
                    Some(line) => frameworks::scope_at(framework, &path, line)?,
                    None => Scope::File(path),
                };
                let request = Request {
                    directory,
                    scope,
                    report: PathBuf::new(),
                    container: None,
                };
                vec![(framework, request)]
            }
        };
        let mut unset = Vec::new();
        for (ix, (framework, request)) in chosen.iter_mut().enumerate() {
            request.report = reports.join(ix.to_string());
            let scratch = reports.join(format!("docker-{ix}"));
            unset.extend(locator.place(*framework, request, &scratch).await?);
        }
        Ok((chosen, unset))
    }

    async fn settle(
        self,
        reports: &Path,
        locator: &Locator,
    ) -> Result<(Vec<Planned>, Vec<Choice>)> {
        let (chosen, unset) = self.choose(reports, locator).await?;
        let planned = chosen.into_iter().map(|(framework, request)| {
            let command = framework.command(&request)?;
            if command.len() > MAX_COMMAND {
                bail!(tr!(
                    "選んだテストが多すぎて、1 つのコマンドに書けません。ファイルかプロジェクトのすべてを実行してください。",
                    "Too many tests are selected for one command. Run the whole file or project instead.",
                    "선택한 테스트가 너무 많아 하나의 명령에 쓸 수 없습니다. 파일이나 프로젝트 전체를 실행하세요."
                ));
            }
            Ok(Planned {
                framework,
                request,
                command,
            })
        });
        let planned: Result<Vec<Planned>> = planned.collect();
        Ok((planned?, unset))
    }
}

/// 結果のファイルを書かせるディレクトリ。使い終わったら消す。
struct ReportDir(PathBuf);

impl ReportDir {
    fn new() -> Result<Self> {
        use std::os::unix::fs::DirBuilderExt as _;
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        loop {
            let number = NEXT.fetch_add(1, Ordering::Relaxed);
            let name = format!("taso-code-tests-{}-{number}", std::process::id());
            let path = std::env::temp_dir().join(name);
            // ほかの利用者が先に作ったものは、使わない。
            match fs::DirBuilder::new().mode(0o700).create(&path) {
                Ok(()) => return Ok(Self(path)),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error.into()),
            }
        }
    }
}

impl Drop for ReportDir {
    fn drop(&mut self) {
        // 消せなくても、OS がいずれ片付ける。
        fs::remove_dir_all(&self.0).ok();
    }
}
