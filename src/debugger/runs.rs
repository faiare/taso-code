//! プロジェクトで動いているデバッグと、いま見ている所（スレッドとフレーム）。
//!
//! 実行の構成ごとに 1 つずつ動かし、構成の番号で見分ける。画面の部品は、ここを見て描き直す。

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::Result;
use futures::StreamExt as _;
use futures::channel::mpsc::unbounded;
use gpui_kit::{
    App, AppContext as _, Context, Entity, EventEmitter, Subscription, Task, WeakEntity,
};

use super::adapters::{self, Language, Setup};
use super::breakpoints::{Breakpoints, BreakpointsChanged};
use super::output::{Output, OutputKind};
use super::protocol::{Evaluated, Frame};
use super::session::{FileBreakpoints, Plan, Session, SessionEvent, Status, Step, ThreadKey};
use super::variables::Variables;
use crate::file_types;
use crate::localization::{tr, tr_format};
use crate::lsp::download::{self, Artifact, Progress};
use crate::lsp::servers;
use crate::notifications::Notice;
use crate::run_configurations::{RunConfiguration, RunConfigurationId, RunConfigurationStore};
use crate::settings::Settings;
use crate::tabs::Tabs;

/// 一度に見せるフレームの数。
const MAX_FRAMES: usize = 200;

/// 動かしてから、止まっていた所の表示を消すまでの時間。ステップのたびに、ちらつかせない。
const LINGER: Duration = Duration::from_millis(200);

pub enum DebuggerEvent {
    /// 動かし始めた。
    Started,
    /// 利用者の見る所で止まった。
    Paused,
    /// ソースの位置を見せる。行と桁は 1 から数える。
    Show {
        path: PathBuf,
        line: u32,
        column: u32,
    },
    /// アダプタをダウンロードしてよいかを尋ねる。
    OfferDownload(AdapterOffer),
}

/// デバッグに要る、まだ入っていないアダプタ。
#[derive(Clone)]
pub struct AdapterOffer {
    pub artifact: &'static Artifact,
    pub destination: PathBuf,
    configuration: RunConfiguration,
}

/// 画面に出す、動いているデバッグの状態。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RunStatus {
    Downloading(Progress),
    /// ビルドなど、始める前の準備。
    Preparing,
    Running,
    Paused {
        /// 例外の文など。
        text: Option<String>,
        is_exception: bool,
    },
    Stopping,
    Ended(Option<String>),
}

enum Phase {
    Downloading(
        Progress,
        #[expect(dead_code, reason = "落とすと取りやめる")] Task<()>,
    ),
    Preparing(#[expect(dead_code, reason = "落とすと取りやめる")] Task<()>),
    Session {
        session: Entity<Session>,
        _subscriptions: [Subscription; 2],
    },
    /// セッションを始める前に、終わった。
    Failed(Option<String>),
}

pub struct Run {
    /// 最後に動かしたときの構成。
    pub configuration: RunConfiguration,
    language: &'static dyn Language,
    phase: Phase,
    /// 止め終わったら、動かし直すか。
    restart: bool,
    pub output: Output,
    pub thread: Option<ThreadKey>,
    pub frames: Vec<Frame>,
    /// フレームを取れなかった理由。
    pub frames_error: Option<String>,
    pub frame: usize,
    pub variables: Entity<Variables>,
    reading: Option<Task<()>>,
}

impl Run {
    pub fn session(&self) -> Option<&Entity<Session>> {
        match &self.phase {
            Phase::Session { session, .. } => Some(session),
            _ => None,
        }
    }

    pub fn status(&self, cx: &App) -> RunStatus {
        let session = match &self.phase {
            Phase::Downloading(progress, _) => return RunStatus::Downloading(*progress),
            Phase::Preparing(_) => return RunStatus::Preparing,
            Phase::Failed(reason) => return RunStatus::Ended(reason.clone()),
            Phase::Session { session, .. } => session.read(cx),
        };
        match session.status() {
            Status::Stopping => RunStatus::Stopping,
            Status::Ended(reason) => RunStatus::Ended(reason.clone()),
            Status::Starting | Status::Active => {
                match self.thread.and_then(|key| session.stop_of(key)) {
                    Some(stop) => RunStatus::Paused {
                        text: stop.text.clone(),
                        is_exception: stop.reason == "exception",
                    },
                    None => RunStatus::Running,
                }
            }
        }
    }

    /// 動いているか、これから動かし直すか。
    pub fn is_live(&self, cx: &App) -> bool {
        self.restart || !matches!(self.status(cx), RunStatus::Ended(_))
    }

    /// 選んでいるスレッドが止まっているか。
    pub fn is_paused(&self, cx: &App) -> bool {
        matches!(self.status(cx), RunStatus::Paused { .. })
    }

    /// 選んでいるフレーム。
    pub fn current_frame(&self) -> Option<&Frame> {
        self.frames.get(self.frame)
    }

    fn clear_position(&mut self, cx: &mut Context<Debugger>) {
        self.frames.clear();
        self.frames_error = None;
        self.frame = 0;
        self.variables.update(cx, Variables::clear);
    }
}

/// フレームの、エディタで開けるソース。
pub fn local_source(frame: &Frame) -> Option<&Path> {
    let source = frame.source.as_ref()?;
    let path = source.path.as_deref()?;
    (source.reference == 0 && path.is_absolute()).then_some(path)
}

/// エディタの行に付ける、いま止まっている所の印。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Position {
    /// 次に動かす行。
    Current,
    /// 選んでいるフレームが、呼び出している行。
    Caller,
}

pub struct Debugger {
    root: PathBuf,
    /// 信頼したプロジェクトか。制限モードでは、ブレークポイントを置くことだけできる。
    trusted: bool,
    /// ダウンロードしたアダプタを置くディレクトリ。
    adapters_dir: Option<PathBuf>,
    /// 設定で足したディレクトリを除いた、プログラムを探すディレクトリ。
    base_search_path: Vec<PathBuf>,
    breakpoints: Entity<Breakpoints>,
    runs: Tabs<Run>,
    /// 編集で行がずれたが、まだ保存していないファイル。保存したら、アダプタに伝える。
    moved: BTreeSet<PathBuf>,
    _breakpoints: Subscription,
}

impl EventEmitter<DebuggerEvent> for Debugger {}
impl EventEmitter<Notice> for Debugger {}

impl Debugger {
    pub fn new(
        root: PathBuf,
        trusted: bool,
        adapters_dir: Option<PathBuf>,
        cx: &mut Context<Self>,
    ) -> Self {
        let breakpoints = cx.new(|cx| Breakpoints::new(root.clone(), cx));
        let changes = cx.subscribe(&breakpoints, |this, _, event, cx| {
            this.breakpoints_changed(event, cx);
            cx.notify();
        });
        let base_search_path = servers::search_path(
            std::env::var_os("PATH").as_deref(),
            crate::app_data::home_dir().as_deref(),
        );
        Self {
            root,
            trusted,
            adapters_dir,
            base_search_path,
            breakpoints,
            runs: Tabs::new(),
            moved: BTreeSet::new(),
            _breakpoints: changes,
        }
    }

    /// 信頼が変わったことを伝える。信頼を取り消したら、動いているものを止める。
    pub fn set_trusted(&mut self, trusted: bool, cx: &mut Context<Self>) {
        self.trusted = trusted;
        if !trusted {
            let ids: Vec<_> = self.runs.iter().map(|run| run.configuration.id).collect();
            for id in ids {
                self.stop(id, cx);
            }
        }
        cx.notify();
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn breakpoints(&self) -> &Entity<Breakpoints> {
        &self.breakpoints
    }

    pub fn runs(&self) -> &Tabs<Run> {
        &self.runs
    }

    pub fn active(&self) -> Option<&Run> {
        self.runs.active_item()
    }

    fn position(&self, id: RunConfigurationId) -> Option<usize> {
        self.runs.position(|run| run.configuration.id == id)
    }

    pub fn run(&self, id: RunConfigurationId) -> Option<&Run> {
        self.runs.get(self.position(id)?)
    }

    fn run_mut(&mut self, id: RunConfigurationId) -> Option<&mut Run> {
        let ix = self.position(id)?;
        self.runs.get_mut(ix)
    }

    /// `session` を動かしているもの。
    fn run_of(&mut self, session: &Entity<Session>) -> Option<&mut Run> {
        self.runs
            .iter_mut()
            .find(|run| run.session() == Some(session))
    }

    pub fn is_live(&self, id: RunConfigurationId, cx: &App) -> bool {
        self.run(id).is_some_and(|run| run.is_live(cx))
    }

    pub fn activate(&mut self, id: RunConfigurationId, cx: &mut Context<Self>) {
        if let Some(ix) = self.position(id) {
            self.runs.activate(ix);
            self.show_position(id, cx);
            cx.notify();
        }
    }

    pub fn reorder(&mut self, from: usize, to: usize, cx: &mut Context<Self>) {
        self.runs.reorder(from, to);
        cx.notify();
    }

    // 始める

    /// `configuration` のデバッグを始める。もう動いていれば、止まっている所から再開する。
    /// 始められなければ、知らせを出す。
    pub fn start(&mut self, configuration: RunConfiguration, cx: &mut Context<Self>) {
        if !self.trusted {
            cx.emit(Notice::warning(tr!(
                "制限モードではデバッグできません。デバッグするには、プロジェクトを信頼してください。",
                "Debugging isn't available in restricted mode. Trust the project to debug it.",
                "제한 모드에서는 디버그할 수 없습니다. 디버그하려면 프로젝트를 신뢰하세요."
            )));
            return;
        }
        let id = configuration.id;
        if self.is_live(id, cx) {
            self.activate(id, cx);
            if self.active().is_some_and(|run| run.is_paused(cx)) {
                self.resume(cx);
            }
            cx.emit(DebuggerEvent::Started);
            return;
        }
        self.launch(configuration, cx);
    }

    fn launch(&mut self, configuration: RunConfiguration, cx: &mut Context<Self>) {
        let name = &configuration.name;
        let Some(debug) = &configuration.debug else {
            cx.emit(Notice::warning(tr_format!(
                "「{name}」はコマンドの構成なので、デバッグできません。構成の「種類」で言語を選んでください。",
                "“{name}” runs a command, so it can't be debugged. Choose a language as its type.",
                "‘{name}’은(는) 명령 구성이므로 디버그할 수 없습니다. 구성의 유형에서 언어를 선택하세요."
            )));
            return;
        };
        let Some(language) = adapters::language(&debug.language) else {
            let language = &debug.language;
            cx.emit(Notice::error(tr_format!(
                "「{name}」をデバッグできません。知らない種類です: {language}",
                "Couldn't debug “{name}”. Unknown type: {language}",
                "‘{name}’을(를) 디버그할 수 없습니다. 알 수 없는 유형입니다: {language}"
            )));
            return;
        };
        let mut setup = self.setup(&configuration, cx);
        if let Some(artifact) = language.artifact(&setup) {
            let Some(destination) = self.adapters_dir.clone() else {
                cx.emit(Notice::error(tr!(
                    "デバッグアダプタを置くディレクトリを決められません",
                    "Couldn't determine where to store debug adapters",
                    "디버그 어댑터를 저장할 디렉터리를 정할 수 없습니다"
                )));
                return;
            };
            setup.installed = artifact.installed(&destination);
            if setup.installed.is_none() {
                cx.emit(DebuggerEvent::OfferDownload(AdapterOffer {
                    artifact,
                    destination,
                    configuration,
                }));
                return;
            }
        }
        let preparing = Self::prepare(language, configuration.id, setup, cx);
        self.replace(configuration, language, Phase::Preparing(preparing), cx);
    }

    /// 利用者が認めたので、アダプタをダウンロードしてから始める。
    pub fn download(&mut self, offer: AdapterOffer, cx: &mut Context<Self>) {
        let AdapterOffer {
            artifact,
            destination,
            configuration,
        } = offer;
        let id = configuration.id;
        let Some(language) = configuration
            .debug
            .as_ref()
            .and_then(|debug| adapters::language(&debug.language))
            .filter(|_| self.trusted && !self.is_live(id, cx))
        else {
            return;
        };
        let search_path = self.search_path(cx);
        let (report, mut progress) = unbounded();
        let installing = cx.background_spawn(async move {
            download::install(artifact, &destination, &search_path, &|progress| {
                report.unbounded_send(progress).ok();
            })
        });
        let task = cx.spawn(async move |this, cx| {
            while let Some(progress) = progress.next().await {
                this.update(cx, |this, cx| {
                    if let Some(run) = this.run_mut(id)
                        && let Phase::Downloading(shown, _) = &mut run.phase
                    {
                        *shown = progress;
                        cx.notify();
                    }
                })
                .ok();
            }
            let installed = installing.await;
            this.update(cx, |this, cx| {
                let Some(ix) = this.position(id) else {
                    return;
                };
                let phase = match installed {
                    Ok(dir) => {
                        let configuration = this.runs.get(ix).map(|run| run.configuration.clone());
                        let Some(configuration) = configuration else {
                            return;
                        };
                        let mut setup = this.setup(&configuration, cx);
                        setup.installed = Some(dir);
                        Phase::Preparing(Self::prepare(language, id, setup, cx))
                    }
                    Err(error) => Phase::Failed(Some(tr_format!(
                        "ダウンロードできません: {error:#}",
                        "Download failed: {error:#}",
                        "다운로드할 수 없습니다: {error:#}"
                    ))),
                };
                this.set_phase(id, phase, cx);
            })
            .ok();
        });
        let phase = Phase::Downloading(artifact.first_step(), task);
        self.replace(configuration, language, phase, cx);
    }

    /// 構成のタブを、`phase` から始める新しいものにする。なければ足す。
    fn replace(
        &mut self,
        configuration: RunConfiguration,
        language: &'static dyn Language,
        phase: Phase,
        cx: &mut Context<Self>,
    ) {
        let id = configuration.id;
        let run = Run {
            configuration,
            language,
            phase,
            restart: false,
            output: Output::default(),
            thread: None,
            frames: Vec::new(),
            frames_error: None,
            frame: 0,
            variables: cx.new(|_| Variables::default()),
            reading: None,
        };
        if let Some(ix) = self.position(id) {
            if let Some(old) = self.runs.get_mut(ix) {
                *old = run;
            }
            self.runs.activate(ix);
        } else {
            let ix = self.runs.insert(run);
            self.runs.activate(ix);
        }
        cx.emit(DebuggerEvent::Started);
        cx.notify();
    }

    fn set_phase(&mut self, id: RunConfigurationId, phase: Phase, cx: &mut Context<Self>) {
        if let Some(run) = self.run_mut(id) {
            run.phase = phase;
            cx.notify();
        }
    }

    fn search_path(&self, cx: &App) -> Vec<PathBuf> {
        let mut dirs = Settings::tool_directories(cx);
        let base = self.base_search_path.iter();
        let base: Vec<_> = base.filter(|dir| !dirs.contains(dir)).cloned().collect();
        dirs.extend(base);
        dirs
    }

    fn setup(&self, configuration: &RunConfiguration, cx: &App) -> Setup {
        let debug = configuration.debug.as_ref();
        Setup {
            directory: configuration.working_directory(&self.root),
            environment: configuration.environment.clone(),
            values: debug.map_or_default(|debug| debug.values.clone()),
            search_path: self.search_path(cx),
            installed: None,
        }
    }

    /// 始め方を決め、決まったら始める。
    fn prepare(
        language: &'static dyn Language,
        id: RunConfigurationId,
        setup: Setup,
        cx: &mut Context<Self>,
    ) -> Task<()> {
        let plan = cx.background_spawn(async move {
            if !setup.directory.is_dir() {
                let directory = setup.directory.display();
                anyhow::bail!(tr_format!(
                    "作業ディレクトリがありません: {directory}",
                    "The working directory does not exist: {directory}",
                    "작업 디렉터리가 없습니다: {directory}"
                ));
            }
            language.prepare(&setup)
        });
        cx.spawn(async move |this, cx| {
            let plan = plan.await;
            this.update(cx, |this, cx| this.begin(id, plan, cx)).ok();
        })
    }

    fn begin(&mut self, id: RunConfigurationId, plan: Result<Plan>, cx: &mut Context<Self>) {
        let Some(language) = self.run(id).map(|run| run.language) else {
            return;
        };
        let phase = match plan {
            Ok(plan) => {
                let breakpoints = self.breakpoints_for(language, cx);
                let session = cx.new(|cx| Session::start(plan, breakpoints, cx));
                Phase::Session {
                    _subscriptions: [
                        cx.subscribe(&session, |this, session, event, cx| {
                            this.session_event(&session, event, cx);
                        }),
                        cx.observe(&session, |_, _, cx| cx.notify()),
                    ],
                    session,
                }
            }
            Err(error) => {
                let reason = format!("{error:#}");
                self.report(id, &reason);
                Phase::Failed(Some(reason))
            }
        };
        self.set_phase(id, phase, cx);
    }

    // ブレークポイント

    fn handles(&self, language: &dyn Language, path: &Path, cx: &App) -> bool {
        let file_type = file_types::language_of(Some(&self.root), path, cx);
        language.file_types().contains(&file_type)
    }

    /// `language` のアダプタに渡すもの。ほかの言語のファイルのものは、渡しても置けないので除く。
    fn breakpoints_for(&self, language: &dyn Language, cx: &App) -> FileBreakpoints {
        let mut all = self.breakpoints.read(cx).all_enabled();
        all.retain(|path, _| self.handles(language, path, cx));
        all
    }

    fn breakpoints_changed(&mut self, event: &BreakpointsChanged, cx: &mut Context<Self>) {
        let BreakpointsChanged { path, by_edit } = event;
        if *by_edit {
            self.moved.insert(path.clone());
        } else {
            self.send_breakpoints(path, cx);
        }
    }

    /// `path` を保存した。編集で行がずれていれば、アダプタに伝える。
    pub fn file_saved(&mut self, path: &Path, cx: &mut Context<Self>) {
        if self.moved.contains(path) {
            self.send_breakpoints(path, cx);
        }
    }

    fn send_breakpoints(&mut self, path: &Path, cx: &mut Context<Self>) {
        self.moved.remove(path);
        let items = self.breakpoints.read(cx).enabled(path);
        let sessions: Vec<_> = self
            .runs
            .iter()
            .filter(|run| self.handles(run.language, path, cx))
            .filter_map(|run| run.session().cloned())
            .collect();
        for session in sessions {
            session.update(cx, |session, cx| {
                session.set_breakpoints(path, items.clone(), cx);
            });
        }
    }

    /// `path` の `line` 行のブレークポイントを、置けないと答えたアダプタの理由。置けると
    /// 答えたものか、まだ答えていないものだけなら `None`。
    pub fn refusal(&self, path: &Path, line: u32, cx: &App) -> Option<String> {
        let mut refused = None;
        for run in self.runs.iter() {
            let Some(session) = run.session().map(|session| session.read(cx)) else {
                continue;
            };
            match session.reported_breakpoint(path, line) {
                Some(reported) if reported.verified => return None,
                Some(reported) => {
                    refused = Some(reported.message.clone().unwrap_or_default());
                }
                None => {}
            }
        }
        refused
    }

    // 止まった所

    fn session_event(
        &mut self,
        session: &Entity<Session>,
        event: &SessionEvent,
        cx: &mut Context<Self>,
    ) {
        match event {
            SessionEvent::Output { category, text } => {
                if let Some(run) = self.run_of(session) {
                    run.output.push(OutputKind::of(category), text);
                }
            }
            SessionEvent::Stopped(thread) => {
                let looking = self.active().is_some_and(|run| run.is_paused(cx))
                    && self.active().and_then(Run::session) != Some(session);
                let Some(run) = self.run_of(session) else {
                    return;
                };
                // 見ている所が止まったままなら、奪わない。
                let is_other = run
                    .thread
                    .is_some_and(|key| key != *thread && session.read(cx).stop_of(key).is_some());
                let id = run.configuration.id;
                if !is_other {
                    run.thread = Some(*thread);
                    if !looking && let Some(ix) = self.position(id) {
                        self.runs.activate(ix);
                    }
                    self.read_frames(id, cx);
                }
                cx.emit(DebuggerEvent::Paused);
            }
            SessionEvent::Ended => {
                let Some(run) = self.run_of(session) else {
                    return;
                };
                if let Status::Ended(Some(reason)) = session.read(cx).status() {
                    run.output.push_message(OutputKind::Error, reason);
                }
                run.thread = None;
                run.reading = None;
                run.clear_position(cx);
                if std::mem::take(&mut run.restart) {
                    let id = run.configuration.id;
                    let configuration = self.latest_configuration(id, cx);
                    if let Some(configuration) = configuration.filter(|_| self.trusted) {
                        self.launch(configuration, cx);
                    }
                }
            }
        }
        cx.notify();
    }

    /// 構成 `id` のスレッドのフレームを読み、ソースのある最初のものを選ぶ。
    fn read_frames(&mut self, id: RunConfigurationId, cx: &mut Context<Self>) {
        let Some(run) = self.run_mut(id) else {
            return;
        };
        let (Some(session), Some(thread)) = (run.session().cloned(), run.thread) else {
            return;
        };
        let frames = session.update(cx, |session, cx| session.frames(thread, 0, MAX_FRAMES, cx));
        run.reading = Some(cx.spawn(async move |this, cx| {
            let frames = frames.await;
            this.update(cx, |this, cx| {
                let Some(run) = this.run_mut(id) else {
                    return;
                };
                run.frames.clear();
                run.frames_error = None;
                match frames {
                    Ok(frames) => {
                        let first = frames
                            .iter()
                            .position(|frame| local_source(frame).is_some_and(Path::is_file));
                        run.frames = frames;
                        this.select_frame(id, first.unwrap_or(0), cx);
                    }
                    Err(error) => {
                        run.frames_error = Some(error.to_string());
                        run.variables.update(cx, Variables::clear);
                    }
                }
                cx.notify();
            })
            .ok();
        }));
    }

    pub fn select_thread(&mut self, thread: ThreadKey, cx: &mut Context<Self>) {
        let Some(id) = self.active().map(|run| run.configuration.id) else {
            return;
        };
        if let Some(run) = self.run_mut(id) {
            run.thread = Some(thread);
            run.reading = None;
            let is_paused = run.is_paused(cx);
            if is_paused {
                self.read_frames(id, cx);
            } else {
                run.clear_position(cx);
            }
            cx.notify();
        }
    }

    /// 前面のデバッグの、`ix` 番目のフレームを選ぶ。
    pub fn select_active_frame(&mut self, ix: usize, cx: &mut Context<Self>) {
        if let Some(id) = self.active().map(|run| run.configuration.id) {
            self.select_frame(id, ix, cx);
        }
    }

    fn select_frame(&mut self, id: RunConfigurationId, ix: usize, cx: &mut Context<Self>) {
        let Some(run) = self.run_mut(id) else {
            return;
        };
        run.frame = ix;
        if let (Some(session), Some(thread), Some(frame)) =
            (run.session().cloned(), run.thread, run.current_frame())
        {
            let frame = frame.id;
            run.variables.update(cx, |variables, cx| {
                variables.show(&session, thread, frame, cx);
            });
        }
        self.show_position(id, cx);
        cx.notify();
    }

    /// 前面のデバッグなら、選んでいるフレームのソースを見せる。
    fn show_position(&self, id: RunConfigurationId, cx: &mut Context<Self>) {
        let Some(run) = self.active().filter(|run| run.configuration.id == id) else {
            return;
        };
        if let Some(frame) = run.current_frame()
            && let Some(path) = local_source(frame)
        {
            cx.emit(DebuggerEvent::Show {
                path: path.to_path_buf(),
                line: frame.line,
                column: frame.column,
            });
        }
    }

    /// `path` の中の、止まっている行（1 から数える）と、その印。
    pub fn position_in(&self, path: &Path) -> Option<(u32, Position)> {
        let run = self.active()?;
        let frame = run.current_frame()?;
        let kind = if run.frame == 0 {
            Position::Current
        } else {
            Position::Caller
        };
        (local_source(frame)? == path).then_some((frame.line, kind))
    }

    // 操作（前面のデバッグに効かせる）

    pub fn resume(&mut self, cx: &mut Context<Self>) {
        self.proceed(Session::resume, cx);
    }

    pub fn step(&mut self, step: Step, cx: &mut Context<Self>) {
        self.proceed(|session, thread, cx| session.step(thread, step, cx), cx);
    }

    fn proceed(
        &mut self,
        go: impl FnOnce(&mut Session, ThreadKey, &mut Context<Session>) -> Task<Result<()>>,
        cx: &mut Context<Self>,
    ) {
        let Some(run) = self.active().filter(|run| run.is_paused(cx)) else {
            return;
        };
        let id = run.configuration.id;
        let (Some(session), Some(thread)) = (run.session().cloned(), run.thread) else {
            return;
        };
        let answer = session.update(cx, |session, cx| go(session, thread, cx));
        let Some(run) = self.run_mut(id) else {
            return;
        };
        // すぐに次の所で止まるなら、`read_frames` がこの処理を置き換える。
        run.reading = Some(cx.spawn(async move |this, cx| {
            let answer = answer.await;
            if answer.is_ok() {
                cx.background_executor().timer(LINGER).await;
            }
            this.update(cx, |this, cx| {
                match answer {
                    Ok(()) => {
                        if let Some(run) = this.run_mut(id)
                            && !run.is_paused(cx)
                        {
                            run.clear_position(cx);
                        }
                    }
                    Err(error) => this.report(id, &error.to_string()),
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    /// 動いているスレッドを、いまの所で止める。
    pub fn pause(&mut self, cx: &mut Context<Self>) {
        let Some(run) = self.active() else {
            return;
        };
        let id = run.configuration.id;
        let Some(session) = run.session().cloned() else {
            return;
        };
        let state = session.read(cx);
        let running = |key: &ThreadKey| state.stop_of(*key).is_none();
        let Some(thread) = run
            .thread
            .filter(running)
            .or_else(|| state.threads().map(|(key, _)| key).find(running))
        else {
            return;
        };
        let answer = session.update(cx, |session, cx| session.pause(thread, cx));
        cx.spawn(async move |this, cx| {
            if let Err(error) = answer.await {
                this.update(cx, |this, cx| {
                    this.report(id, &error.to_string());
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
    }

    fn report(&mut self, id: RunConfigurationId, message: &str) {
        if let Some(run) = self.run_mut(id) {
            run.output.push_message(OutputKind::Error, message);
        }
    }

    /// 構成 `id` のデバッグを終える。タブと出力は残す。
    pub fn stop(&mut self, id: RunConfigurationId, cx: &mut Context<Self>) {
        let Some(run) = self.run_mut(id) else {
            return;
        };
        run.restart = false;
        match &run.phase {
            Phase::Session { session, .. } => session.clone().update(cx, Session::stop),
            Phase::Downloading(..) | Phase::Preparing(_) => run.phase = Phase::Failed(None),
            Phase::Failed(_) => {}
        }
        cx.notify();
    }

    /// 構成 `id` を、止め終わってから、もう一度始める。
    pub fn restart(&mut self, id: RunConfigurationId, cx: &mut Context<Self>) {
        if !self.is_live(id, cx) {
            if let Some(configuration) = self.latest_configuration(id, cx) {
                self.start(configuration, cx);
            }
            return;
        }
        self.stop(id, cx);
        if self.run(id).is_some_and(|run| run.session().is_some()) {
            if let Some(run) = self.run_mut(id) {
                run.restart = true;
            }
        } else if let Some(configuration) = self.latest_configuration(id, cx) {
            self.launch(configuration, cx);
        }
    }

    /// 直していれば直した後の、消していれば前に動かしたときの構成。
    fn latest_configuration(&self, id: RunConfigurationId, cx: &App) -> Option<RunConfiguration> {
        RunConfigurationStore::get(&self.root, cx)
            .and_then(|saved| saved.get(id))
            .or_else(|| self.run(id).map(|run| &run.configuration))
            .cloned()
    }

    /// 構成 `id` のタブを閉じる。動いていれば止める。
    pub fn close(&mut self, id: RunConfigurationId, cx: &mut Context<Self>) {
        self.stop(id, cx);
        if let Some(run) = self.position(id).and_then(|ix| self.runs.remove(ix)) {
            // 止め終わるまで、セッションを持つ。
            if let Some(session) = run.session().cloned() {
                hold_until_ended(session, cx);
            }
        }
        cx.notify();
    }

    // 式

    /// 選んでいるフレームで `expression` を評価し、出力に出す。
    pub fn evaluate(&mut self, expression: &str, cx: &mut Context<Self>) {
        let Some(id) = self.active().map(|run| run.configuration.id) else {
            return;
        };
        let answer = self.ask(expression, "repl", cx);
        if let Some(run) = self.run_mut(id) {
            run.output
                .push_message(OutputKind::Input, &format!("> {expression}"));
        }
        cx.notify();
        let Some(answer) = answer else {
            let message = tr!(
                "止まっている間だけ、式を評価できます",
                "Expressions can be evaluated only while paused",
                "일시 중지된 동안에만 식을 평가할 수 있습니다"
            );
            self.report(id, message);
            return;
        };
        cx.spawn(async move |this, cx| {
            let answer = answer.await;
            this.update(cx, |this, cx| {
                match answer {
                    Ok(Evaluated { result, .. }) => {
                        if let Some(run) = this.run_mut(id) {
                            run.output.push_message(OutputKind::Console, &result);
                        }
                    }
                    Err(error) => this.report(id, &error.to_string()),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// 選んでいるフレームで `expression` を評価する。止まっていなければ `None`。
    pub fn ask(
        &self,
        expression: &str,
        purpose: &str,
        cx: &mut Context<Self>,
    ) -> Option<Task<Result<Evaluated>>> {
        let run = self.active().filter(|run| run.is_paused(cx))?;
        let (session, thread) = (run.session()?.clone(), run.thread?);
        let frame = run.current_frame()?.id;
        Some(session.update(cx, |session, cx| {
            session.evaluate(thread, frame, expression, purpose, cx)
        }))
    }

    pub fn clear_output(&mut self, cx: &mut Context<Self>) {
        if let Some(ix) = self.runs.active()
            && let Some(run) = self.runs.get_mut(ix)
        {
            run.output.clear();
            cx.notify();
        }
    }
}

/// `session` を、終わるまで持っておく。
fn hold_until_ended(session: Entity<Session>, cx: &mut Context<Debugger>) {
    if matches!(session.read(cx).status(), Status::Ended(_)) {
        return;
    }
    let (sender, mut ended) = unbounded::<()>();
    let events = cx.subscribe(&session, move |_, _, event, _| {
        if *event == SessionEvent::Ended {
            sender.unbounded_send(()).ok();
        }
    });
    cx.spawn(async move |_: WeakEntity<Debugger>, _| {
        ended.next().await;
        drop((events, session));
    })
    .detach();
}
