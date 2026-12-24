use std::cell::RefCell;
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui_kit::component::input::{EditorState, Rope};
use gpui_kit::component::v_flex;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{
    AnyWindowHandle, AppContext as _, Bounds, Context, Entity, IntoElement, ParentElement as _,
    Render, Styled as _, TestAppContext, Window, WindowBounds, WindowOptions, div, point, px, size,
};
use lsp_types::Position;
use serde_json::{Value, json};

use super::{Answered, MAX_EXCERPT, OpenUsage, Usages, excerpt, hint, rows, usages_in};
use crate::editor_tabs::EditorTabs;
use crate::localization::{self, Language};
use crate::lsp::tests::{Project, logged, project};
use crate::lsp::{Encoding, LanguageServers, Reference};
use crate::settings::Settings;
use crate::test_wait::wait_until;

const REFERENCES: &str = "textDocument/references";

fn reference(path: &Path, line: u32, column: u32) -> Reference {
    Reference {
        path: path.to_path_buf(),
        position: Position::new(line, column),
        encoding: Encoding::Utf16,
        is_declaration: false,
    }
}

#[test]
fn the_same_place_counted_in_different_encodings_is_listed_once() {
    let path = Path::new("/a.php");
    let text = Rope::from("x\n  /* 😀 */ hello(); hello();\n");
    let in_bytes = Reference {
        encoding: Encoding::Utf8,
        is_declaration: true,
        ..reference(path, 1, 13)
    };

    let usages = usages_in(
        &[
            reference(path, 1, 20),
            reference(path, 1, 11),
            in_bytes.clone(),
        ],
        Some(&text),
    );

    let found: Vec<_> = usages
        .iter()
        .map(|usage| (usage.position, usage.encoding, usage.is_declaration))
        .collect();
    assert_eq!(
        found,
        [
            (Position::new(1, 10), Encoding::Utf32, true),
            (Position::new(1, 19), Encoding::Utf32, false),
        ]
    );
    assert_eq!(
        usages[0].line.as_deref(),
        Some("/* 😀 */ hello(); hello();")
    );

    // 本文がなければ比べられないので、数え方が同じものだけをまとめる。
    let unread = usages_in(
        &[reference(path, 1, 11), reference(path, 1, 11), in_bytes],
        None,
    );
    assert_eq!(unread.len(), 2);
    assert!(unread.iter().all(|usage| usage.line.is_none()));
}

#[test]
fn places_outside_the_text_keep_only_their_line_number() {
    let path = Path::new("/a.php");
    let text = Rope::from("one\ntwo");

    let usages = usages_in(
        &[
            reference(path, 0, 99),
            reference(path, 1, 0),
            reference(path, 50, 3),
        ],
        Some(&text),
    );

    let found: Vec<_> = usages
        .iter()
        .map(|usage| (usage.position.line, usage.line.as_deref()))
        .collect();
    assert_eq!(found, [(0, Some("one")), (1, Some("two")), (50, None)]);
}

#[test]
fn long_lines_are_cut_around_the_usage() {
    let text = Rope::from(format!("\t{}NAME{}", "a".repeat(1_000), "b".repeat(1_000)).as_str());

    let head = excerpt(&text, Position::new(0, 1));
    assert_eq!(head, format!("{}…", "a".repeat(MAX_EXCERPT)));

    let middle = excerpt(&text, Position::new(0, 1_001));
    assert!(middle.starts_with("…a") && middle.ends_with("b…"));
    assert!(middle.contains("NAME"));

    let end = excerpt(&text, Position::new(0, 99_999));
    assert_eq!(end, "…");
}

/// タブと一覧を並べた、ウィンドウの役。
struct Panel {
    tabs: Entity<EditorTabs>,
    usages: Entity<Usages>,
}

impl Render for Panel {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .size_full()
            .child(div().h(px(200.)).child(self.tabs.clone()))
            .child(div().h(px(300.)).child(self.usages.clone()))
    }
}

struct Setup {
    root: PathBuf,
    window: AnyWindowHandle,
    tabs: Entity<EditorTabs>,
    usages: Entity<Usages>,
    servers: Entity<LanguageServers>,
}

impl Setup {
    async fn new(cx: &mut TestAppContext, root: &Path) -> Self {
        cx.update(gpui_kit::init);
        let root = root.to_path_buf();
        let tabs = cx.update(|cx| cx.new(EditorTabs::new));
        let servers = cx.update(|cx| cx.new(|_| LanguageServers::new(root.clone(), None)));
        let usages = cx.update(|cx| cx.new(|_| Usages::new(root.clone(), tabs.clone())));
        let (window, _) = cx
            .update(|cx| {
                let (tabs, usages) = (tabs.clone(), usages.clone());
                gpui_kit::open_window(
                    WindowOptions {
                        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                            point(px(0.), px(0.)),
                            size(px(800.), px(500.)),
                        ))),
                        ..Default::default()
                    },
                    cx,
                    |_, cx| cx.new(|_| Panel { tabs, usages }),
                )
            })
            .await
            .expect("open test window");
        Self {
            root,
            window,
            tabs,
            usages,
            servers,
        }
    }

    /// `path` をタブで開き、言語サーバーにも見せる。
    fn open(&self, cx: &mut TestAppContext, path: &Path) -> Entity<EditorState> {
        cx.update_window(self.window, |_, window, cx| {
            self.tabs
                .update(cx, |tabs, cx| tabs.open(path.to_path_buf(), window, cx));
        })
        .unwrap();
        wait_until(cx, |cx| {
            cx.read(|cx| self.tabs.read(cx).active_path() == Some(path))
        });
        let editor = cx.read(|cx| self.tabs.read(cx).active_editor().cloned().unwrap());
        cx.update(|cx| {
            self.servers.update(cx, |servers, cx| {
                servers.open_document(path.to_path_buf(), editor.clone(), cx);
            });
        });
        editor
    }

    /// `offset` にカーソルを置いて調べる。
    fn search(&self, cx: &mut TestAppContext, editor: &Entity<EditorState>, offset: usize) {
        cx.update(|cx| {
            editor.update(cx, |state, cx| {
                state.set_selected_range(offset..offset, cx);
            });
            self.usages
                .update(cx, |usages, cx| usages.search(&self.servers, editor, cx));
        });
    }

    /// サーバーを通さずに、答えを一覧に出す。
    fn show(&self, cx: &mut TestAppContext, path: &Path, references: Vec<Reference>) {
        let answered = Answered {
            path: path.to_path_buf(),
            references,
            open_text: None,
        };
        cx.update(|cx| {
            self.usages.update(cx, |usages, cx| {
                usages.show_rows("name", rows(vec![answered]), cx);
            });
        });
    }

    fn labels(&self, cx: &mut TestAppContext) -> Vec<String> {
        cx.update_window(self.window, |_, window, cx| {
            window.render_frame(cx);
            (0..)
                .map_while(|ix| window.try_find(super::row_id(ix)))
                .filter_map(|element| element.label().map(str::to_owned))
                .collect()
        })
        .unwrap()
    }

    fn label(&self, cx: &mut TestAppContext, id: &'static str) -> Option<String> {
        cx.update_window(self.window, |_, window, cx| {
            window.render_frame(cx);
            window
                .try_find(id)
                .and_then(|element| element.label().map(str::to_owned))
        })
        .unwrap()
    }

    fn message(&self, cx: &mut TestAppContext) -> Option<String> {
        self.label(cx, "usages-message")
    }
}

fn location(path: &Path, line: u32, column: u32) -> Value {
    json!({
        "uri": format!("file://{}", path.display()),
        "range": {
            "start": {"line": line, "character": column},
            "end": {"line": line, "character": column + 1}
        }
    })
}

/// 使用箇所に、`answers` を順に答えるサーバー。
fn configure(project: &Project, answers: &Value, extra: &Value) {
    let mut config = json!({
        "capabilities": {
            "positionEncoding": "utf-16",
            "textDocumentSync": 2,
            "referencesProvider": true
        },
        "answers": {REFERENCES: answers},
        "results": {"textDocument/definition": location(&project.file, 0, 4)}
    });
    for (key, value) in extra.as_object().unwrap() {
        config[key] = value.clone();
    }
    project.configure(&config);
}

#[gpui_kit::test]
async fn usages_are_listed_with_the_text_of_the_editor_or_the_disk(cx: &mut TestAppContext) {
    let project = project("7.1.2");
    let main = project.file.clone();
    let closed = project.root.join("src/closed.ts");
    let binary = project.root.join("src/z.bin");
    fs::write(&closed, "import x;\n    use(a);\n").unwrap();
    fs::write(&binary, [0, 1, 2]).unwrap();
    configure(
        &project,
        &json!([
            [
                location(&closed, 1, 8),
                location(&main, 1, 0),
                location(&main, 0, 4),
                location(&binary, 6, 0),
                location(&project.root.join("src/gone.ts"), 2, 0),
            ],
            []
        ]),
        &json!({}),
    );
    let setup = Setup::new(cx, &project.root).await;
    assert_eq!(setup.message(cx), Some(cx.read(hint).to_string()));
    let editor = setup.open(cx, &main);
    // 保存していない変更も、エディタの本文から出す。
    cx.update_window(setup.window, |_, window, cx| {
        editor.update(cx, |state, cx| {
            state.set_value("let a = 1;\na += 2;\n", window, cx);
        });
    })
    .unwrap();

    setup.search(cx, &editor, 4);
    assert_eq!(
        setup.message(cx).as_deref(),
        Some("「a」の使用箇所を調べています…")
    );
    wait_until(cx, |cx| setup.message(cx).is_none());

    assert_eq!(
        setup.label(cx, "usages-summary").as_deref(),
        Some("「a」の使用箇所 4 件、宣言 1 件")
    );
    assert_eq!(
        setup.labels(cx),
        [
            "src/closed.ts、1 件",
            "2 行、use(a);",
            "src/gone.ts、1 件",
            "3 行",
            "src/main.ts、2 件",
            "宣言、1 行、let a = 1;",
            "2 行、a += 2;",
            "src/z.bin、1 件",
            "7 行",
        ]
    );

    setup.search(cx, &editor, 4);
    wait_until(cx, |cx| {
        setup.message(cx).as_deref() == Some("「a」の使用箇所は見つかりませんでした")
    });
}

#[gpui_kit::test]
async fn a_late_answer_does_not_replace_a_newer_search(cx: &mut TestAppContext) {
    let project = project("7.1.2");
    let main = project.file.clone();
    fs::write(&main, "let a = b;\n").unwrap();
    let held = project.root.join("held");
    fs::write(&held, "").unwrap();
    configure(
        &project,
        &json!([[location(&main, 0, 4)], [location(&main, 0, 8)]]),
        &json!({"holdAnswer": {REFERENCES: held}}),
    );
    let setup = Setup::new(cx, &project.root).await;
    let editor = setup.open(cx, &main);

    setup.search(cx, &editor, 4);
    wait_until(cx, |_| logged(&project.log, REFERENCES).len() == 1);
    setup.search(cx, &editor, 8);
    cx.run_until_parked();
    fs::remove_file(&held).unwrap();

    wait_until(cx, |cx| setup.message(cx).is_none());
    assert_eq!(
        setup.label(cx, "usages-summary").as_deref(),
        Some("「b」の使用箇所 1 件")
    );
    assert_eq!(logged(&project.log, REFERENCES).len(), 2);
}

#[gpui_kit::test]
async fn reasons_for_having_nothing_to_list_are_told(cx: &mut TestAppContext) {
    let project = project("7.1.2");
    // 偽のサーバーは、設定しなければ使用箇所の検索に対応していない。
    let setup = Setup::new(cx, &project.root).await;
    let editor = setup.open(cx, &project.file);

    setup.search(cx, &editor, 7);
    assert_eq!(
        setup.message(cx).as_deref(),
        Some("カーソルの位置に、使用箇所を調べられる名前がありません")
    );

    setup.search(cx, &editor, 4);
    wait_until(cx, |cx| {
        setup.message(cx).is_some_and(|message| {
            message
                == "「a」の使用箇所を調べられません：\
                    このファイルの言語サーバーは、使用箇所の検索に対応していません"
        })
    });

    let text = project.root.join("note.txt");
    fs::write(&text, "word\n").unwrap();
    let editor = setup.open(cx, &text);
    setup.search(cx, &editor, 1);
    assert_eq!(
        setup.message(cx).as_deref(),
        Some("このファイルに対応する言語サーバーがありません")
    );
}

#[gpui_kit::test]
async fn clicking_a_usage_asks_to_open_its_position(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let setup = Setup::new(cx, &dir.path().canonicalize().unwrap()).await;
    let path = setup.root.join("a.ts");
    fs::write(&path, "let 😀 = a;\n").unwrap();
    setup.show(cx, &path, vec![reference(&path, 0, 9)]);
    let opened = Rc::new(RefCell::new(Vec::new()));
    cx.update(|cx| {
        let opened = opened.clone();
        cx.subscribe(&setup.usages, move |_, event: &OpenUsage, _| {
            opened
                .borrow_mut()
                .push((event.path.clone(), event.position, event.encoding));
        })
        .detach();
    });

    cx.update_window(setup.window, |_, window, cx| {
        window.render_frame(cx);
        // 見出しでは移動しない。
        window.click(super::row_id(0), cx);
        window.click(super::row_id(1), cx);
    })
    .unwrap();
    cx.run_until_parked();

    assert_eq!(
        *opened.borrow(),
        [(path, Position::new(0, 8), Encoding::Utf32)]
    );
}

#[gpui_kit::test]
async fn only_the_visible_rows_are_drawn_and_clearing_forgets_them(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let setup = Setup::new(cx, &dir.path().canonicalize().unwrap()).await;
    let path = setup.root.join("a.ts");
    let many = (0..5_000).map(|line| reference(&path, line, 0)).collect();
    setup.show(cx, &path, many);

    let drawn = setup.labels(cx).len();
    assert!((5..50).contains(&drawn), "{drawn}");

    cx.update(|cx| setup.usages.update(cx, Usages::clear));
    assert_eq!(setup.message(cx), Some(cx.read(hint).to_string()));
}

#[gpui_kit::test]
async fn what_is_shown_follows_the_language(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let setup = Setup::new(cx, &dir.path().canonicalize().unwrap()).await;
    cx.update(|cx| {
        Settings::init_with_file(None, cx);
        localization::follow_settings(cx);
    });
    let choose = |cx: &mut TestAppContext, language| {
        cx.update(|cx| Settings::set_language(Some(language), cx));
        cx.run_until_parked();
    };
    let path = setup.root.join("a.ts");
    fs::write(&path, "let a = 1;\na;\n").unwrap();
    let declaration = Reference {
        is_declaration: true,
        ..reference(&path, 0, 4)
    };
    setup.show(cx, &path, vec![declaration, reference(&path, 1, 0)]);

    choose(cx, Language::English);
    assert_eq!(
        setup.label(cx, "usages-summary").as_deref(),
        Some("1 usage and 1 declaration of “name”")
    );
    assert_eq!(
        setup.labels(cx),
        [
            "a.ts, 2 items",
            "declaration, line 1, let a = 1;",
            "line 2, a;"
        ]
    );
    choose(cx, Language::Korean);
    assert_eq!(
        setup.label(cx, "usages-summary").as_deref(),
        Some("‘name’의 사용 위치 1개, 선언 1개")
    );

    cx.update(|cx| {
        setup
            .usages
            .update(cx, |usages, cx| usages.show_rows("name", Vec::new(), cx));
    });
    assert_eq!(
        setup.message(cx).as_deref(),
        Some("‘name’의 사용 위치가 없습니다")
    );
    choose(cx, Language::English);
    assert_eq!(
        setup.message(cx).as_deref(),
        Some("No usages of “name” found")
    );
}
