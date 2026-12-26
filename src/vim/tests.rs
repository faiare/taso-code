use super::*;

/// 画面なしのエディタ。`|` がカーソルの位置。いくつあってもよく、最初のものが主なカーソル。
struct Editor {
    vim: Vim,
    shared: Shared,
    text: String,
    selections: Vec<Selection>,
    language: &'static str,
    clipboard: Option<String>,
    asked: Option<bool>,
}

impl Editor {
    fn new(marked: &str) -> Self {
        let mut text = String::new();
        let mut selections = Vec::new();
        for part in marked.split_inclusive('|') {
            text.push_str(part.trim_end_matches('|'));
            if part.ends_with('|') {
                selections.push((text.len()..text.len(), false));
            }
        }
        assert!(!selections.is_empty(), "カーソルがない: {marked:?}");
        Self {
            vim: Vim::default(),
            shared: Shared::default(),
            text,
            selections,
            language: "text",
            clipboard: None,
            asked: None,
        }
    }

    fn cursor(&self) -> usize {
        cursors::cursor_of(&self.selections[0])
    }

    /// 部品と同じく、主なカーソルのほかを前から順に並べ、重なるカーソルを 1 つにする。
    fn select(&mut self, mut selections: Vec<Selection>) {
        selections[1..].sort_by_key(|(range, _)| range.start);
        let mut kept: Vec<Selection> = Vec::new();
        for selection in selections {
            let (range, _) = &selection;
            let overlaps = kept.iter().any(|(other, _)| {
                other == range || (other.start < range.end && range.start < other.end)
            });
            if !overlaps {
                kept.push(selection);
            }
        }
        self.selections = kept;
    }

    fn view<R>(&mut self, f: impl FnOnce(&mut Vim, &View, &mut Shared) -> R) -> R {
        let clipboard = self.clipboard.clone();
        let view = View {
            text: &self.text,
            selections: &self.selections,
            cursor: self.cursor(),
            rank: 0,
            page: 10,
            unit: "    ",
            widths: Widths { tab: 4, wide: 200 },
            language: self.language,
            is_hidden: None,
            clipboard: &|| clipboard.clone(),
        };
        let result = f(&mut self.vim, &view, &mut self.shared);
        if let Some(text) = self.shared.registers.take_outgoing() {
            self.clipboard = Some(text.to_string());
        }
        result
    }

    fn apply(&mut self, outcome: Outcome) {
        match outcome {
            Outcome::Select(selections) => self.select(selections),
            Outcome::Change(change) => {
                for edit in change.edits.iter().rev() {
                    self.text.replace_range(edit.range.clone(), &edit.text);
                }
                let cursors = change.selections.into_iter().map(|range| (range, false));
                self.select(cursors.collect());
            }
            Outcome::AskSearch { forward } => self.asked = Some(forward),
            Outcome::Pass | Outcome::Nothing | Outcome::Undo(_) | Outcome::Redo(_) => {}
        }
    }

    /// 挿入モードで、すべてのカーソルに文字を入れる。
    fn insert(&mut self, text: &str) {
        let mut cursors: Vec<usize> = self.selections.iter().map(cursors::cursor_of).collect();
        for ix in 0..cursors.len() {
            let at = cursors[ix];
            self.text.insert_str(at, text);
            for (other, cursor) in cursors.iter_mut().enumerate() {
                if *cursor > at || other == ix {
                    *cursor += text.len();
                }
            }
        }
        self.selections = cursors.into_iter().map(|at| (at..at, false)).collect();
    }

    fn key(&mut self, key: Key) -> &mut Self {
        let outcome = self.view(|vim, view, shared| vim.press(key, view, shared));
        self.apply(outcome);
        self
    }

    /// 文字を順に打つ。挿入モードでは本文に入る。`␛` は Esc、`⏎` は Enter。
    fn keys(&mut self, keys: &str) -> &mut Self {
        for char in keys.chars() {
            match char {
                '␛' => {
                    self.key(Key::Escape);
                }
                '⏎' => {
                    self.key(Key::Enter);
                }
                _ if self.vim.mode() == Mode::Insert => {
                    self.insert(char.encode_utf8(&mut [0; 4]));
                }
                _ => {
                    self.key(Key::Char(char));
                }
            }
        }
        self
    }

    fn search(&mut self, text: &str) -> bool {
        let forward = self.asked.take().expect("a search was asked for");
        let search = Search::new(text.to_owned(), forward);
        let outcome = self.view(|vim, view, shared| vim.search(search, view, shared));
        let is_found = outcome.is_some();
        self.apply(outcome.unwrap_or(Outcome::Nothing));
        is_found
    }

    fn marked(&self) -> String {
        let mut text = self.text.clone();
        let mut cursors: Vec<usize> = self.selections.iter().map(cursors::cursor_of).collect();
        cursors.sort_unstable();
        for cursor in cursors.into_iter().rev() {
            text.insert(cursor, '|');
        }
        text
    }

    fn selected(&self) -> &str {
        &self.text[self.selections[0].0.clone()]
    }
}

#[track_caller]
fn check(cases: &[(&str, &str, &str)]) {
    for (before, keys, after) in cases {
        let mut editor = Editor::new(before);
        assert_eq!(editor.keys(keys).marked(), *after, "{before:?} で {keys}");
    }
}

#[test]
fn motions_move_the_cursor() {
    check(&[
        ("|abc", "ll", "ab|c"),
        ("|abc", "9l", "ab|c"),
        ("ab|c\nd", "l", "ab|c\nd"),
        ("ab|c", "h", "a|bc"),
        ("ab\n|cd", "h", "ab\n|cd"),
        ("abc\na\nab|c", "kk", "ab|c\na\nabc"),
        ("ab|c\na\nabc", "jj", "abc\na\nab|c"),
        ("|ab\nabcd\nabc", "$jj", "ab\nabcd\nab|c"),
        ("a\n|b\n", "j", "a\n|b\n"),
        ("|foo(bar) baz", "w", "foo|(bar) baz"),
        ("|foo(bar) baz", "W", "foo(bar) |baz"),
        ("|foo\n\nbar", "w", "foo\n|\nbar"),
        ("|foo\n\n  bar", "ww", "foo\n\n  |bar"),
        ("|foo bar", "e", "fo|o bar"),
        ("fo|o bar", "e", "foo ba|r"),
        ("foo ba|r", "b", "foo |bar"),
        ("foo |bar", "bb", "|foo bar"),
        ("foo ba|r", "ge", "fo|o bar"),
        ("  a|bc", "0", "|  abc"),
        ("  ab|c", "^", "  |abc"),
        ("|abc\ndef", "$", "ab|c\ndef"),
        ("a\nb\n|c\n", "gg", "|a\nb\nc\n"),
        ("|a\nb\n  c\n", "G", "a\nb\n  |c\n"),
        ("|a\nb\nc\n", "2G", "a\n|b\nc\n"),
        ("|a\n\nb\n\nc", "}", "a\n|\nb\n\nc"),
        ("a\n\nb\n\n|c", "{", "a\n\nb\n|\nc"),
        ("|f(a[1], b)", "%", "f(a[1], b|)"),
        ("f(a[1], b|)", "%", "f|(a[1], b)"),
        ("|a,b,c", "f,;", "a,b|,c"),
        ("|a,b,c", "t,;", "a,|b,c"),
        ("a,b,|c", "F,,", "a,b|,c"),
        ("|a,b,c", "2f,", "a,b|,c"),
        ("|a\n  b", "⏎", "a\n  |b"),
    ]);
}

#[test]
fn words_follow_the_kind_of_japanese_characters() {
    check(&[
        ("|日本語のテスト", "w", "日本語|のテスト"),
        ("|日本語のテスト", "ww", "日本語の|テスト"),
        ("|日本語のテスト", "dw", "|のテスト"),
        ("|e\u{301}a", "x", "|a"),
        ("|한국어 문서", "dw", "|문서"),
    ]);
}

#[test]
fn operators_work_on_motions() {
    check(&[
        ("|foo bar", "dw", "|bar"),
        ("foo |bar\nbaz", "dw", "foo| \nbaz"),
        ("|a b c d", "d2w", "|c d"),
        ("|a b c d", "2dw", "|c d"),
        ("|foo bar", "cwx␛", "|x bar"),
        ("fo|o bar", "cwx␛", "fo|x bar"),
        ("|foo bar", "de", "| bar"),
        ("foo b|ar", "db", "foo |ar"),
        ("fo|o bar", "d$", "f|o"),
        ("fo|o bar", "D", "f|o"),
        ("fo|o bar", "Cx␛", "fo|x"),
        ("foo |bar", "d0", "|bar"),
        ("a\n|b\nc\nd\n", "dj", "a\n|d\n"),
        ("a\nb\n|c\nd\n", "dk", "a\n|d\n"),
        ("a\n|b\nc", "dG", "|a"),
        ("|f(a, b)", "dt,", "|, b)"),
        ("|f(a, b)", "df,", "| b)"),
        ("f|(a, b)c", "d%", "f|c"),
        ("|a\nb\n\nc", "d}", "|\nc"),
        ("a|b", "dl", "|a"),
        ("|abc", "d9l", "|"),
        ("a\n|b", "dj", "a\n|b"),
    ]);
}

#[test]
fn doubled_operators_work_on_lines() {
    check(&[
        ("a\n|b\nc\n", "dd", "a\n|c\n"),
        ("a\n|b\n", "dd", "|a\n"),
        ("a\n|b", "dd", "|a"),
        ("|a", "dd", "|"),
        ("|a\nb\nc\n", "2dd", "|c\n"),
        ("|a\nb\nc\n", "9dd", "|"),
        ("a\r\n|b\r\nc", "dd", "a\r\n|c"),
        ("a\n    b|c\nd", "ccx␛", "a\n    |x\nd"),
        ("a\n    b|c\nd", "Sx␛", "a\n    |x\nd"),
        ("|a\nb\n", "yyp", "a\n|a\nb\n"),
        ("a\n|b", "yyp", "a\nb\n|b"),
        ("a\n|b", "yyP", "a\n|b\nb"),
        ("|a\nb\nc", "2yyjjp", "a\nb\nc\n|a\nb"),
        ("|a\nb\nc\n", "ddp", "b\n|a\nc\n"),
        ("|\nb", "yyjp", "\nb\n|"),
    ]);
}

#[test]
fn an_operator_with_another_key_is_cancelled() {
    check(&[
        ("|ab\ncd", "dzzx", "|b\ncd"),
        ("|ab\ncd", "dyx", "|b\ncd"),
        ("|ab\ncd", "d␛x", "|b\ncd"),
        ("|ab\ncd", ">jx", "|b\ncd"),
    ]);
}

#[test]
fn text_objects() {
    check(&[
        ("foo b|ar baz", "diw", "foo | baz"),
        ("foo b|ar baz", "daw", "foo |baz"),
        ("foo b|ar", "daw", "fo|o"),
        ("a.b|c.d e", "diW", "| e"),
        ("x = \"a |b\";", "di\"", "x = \"|\";"),
        ("|x = \"ab\";", "ci\"c␛", "x = \"|c\";"),
        ("x = \"a\\\"|b\";", "di\"", "x = \"|\";"),
        ("x = \"|b\" y", "da\"", "x = |y"),
        ("f(a, (|b), c)", "di(", "f(a, (|), c)"),
        ("f(a, (b)|, c)", "dib", "f(|)"),
        ("f(a, |b)", "da)", "|f"),
        ("[|1]", "ci]2␛", "[|2]"),
        ("<|p>", "di<", "<|>"),
        ("f {\n    a|;\n    b;\n}", "diB", "f {\n|}"),
        ("f {\n    a|;\n    b;\n}", "ci{c␛", "f {\n    |c\n}"),
        ("f {|}", "ci{c␛", "f {|c}"),
        ("a\n|b\n\nc\n", "dip", "|\nc\n"),
        ("a\n|b\n\nc\n", "dap", "|c\n"),
        ("a|b", "di(", "a|b"),
    ]);
}

#[test]
fn inserting() {
    check(&[
        ("a|b", "ix␛", "a|xb"),
        ("a|b", "ax␛", "ab|x"),
        ("|", "ax␛", "|x"),
        ("  a|b", "Ix␛", "  |xab"),
        ("|ab\nc", "Ax␛", "ab|x\nc"),
        ("|a\nb", "ox␛", "a\n|x\nb"),
        ("a\n|b", "Ox␛", "a\n|x\nb"),
        ("|abc", "sx␛", "|xbc"),
        ("|abc", "2sx␛", "|xc"),
    ]);
}

#[test]
fn small_edits() {
    check(&[
        ("a|bc", "x", "a|c"),
        ("ab|c", "x", "a|b"),
        ("|abc", "2x", "|c"),
        ("|\na", "x", "|\na"),
        ("ab|c", "X", "a|c"),
        ("|abc", "rx", "|xbc"),
        ("|abc", "2rx", "x|xc"),
        ("|abc", "9rx", "|abc"),
        ("|abc", "xp", "b|ac"),
        ("|abc", "xP", "|abc"),
        ("|abc", "x3p", "baa|ac"),
        ("|aBc", "~~", "Ab|c"),
        ("|a\nb", "J", "a| b"),
    ]);
}

#[test]
fn visual_selections() {
    check(&[
        ("|abcd", "vld", "|cd"),
        ("abc|d", "vhd", "a|b"),
        ("|abcd", "vlohd", "|cd"),
        ("|a\nb\nc", "Vjd", "|c"),
        ("|a b\nc", "vwy$p", "a ba |b\nc"),
        ("|abc", "vlcx␛", "|xc"),
        ("foo b|ar baz", "viwd", "foo | baz"),
        ("|foo bar", "yiwwviwp", "foo fo|o"),
        ("|a\nb\nc", "yyjVp", "a\n|a\nc"),
        ("|abc", "vlU", "|ABc"),
        ("|abc\nd", "vjrx", "|xxx\nx"),
        ("|a\nb\nc", "VjJ", "a| b\nc"),
        ("|abc", "vl␛", "a|bc"),
        ("|abc", "vlvx", "a|c"),
        ("f(|a, b)", "vi(d", "f(|)"),
    ]);
}

#[test]
fn visual_modes_show_what_is_selected() {
    let mut editor = Editor::new("ab|c\nd");
    assert_eq!(editor.keys("vh").selected(), "bc");
    assert!(editor.selections[0].1, "カーソルは前の端にある");
    assert_eq!(editor.vim.label(), "VISUAL");
    assert_eq!(editor.keys("V").selected(), "abc");
    assert_eq!(editor.vim.label(), "VISUAL LINE");
    assert_eq!(editor.keys("j").selected(), "abc\nd");
    editor.keys("V");
    assert_eq!(editor.vim.mode(), Mode::Normal);
}

#[test]
fn a_selection_made_elsewhere_starts_the_visual_mode() {
    let mut editor = Editor::new("|abcd");
    editor.selections = vec![(1..3, false)];
    let picked = |first, last, is_empty| Picked {
        first,
        last,
        reversed: false,
        is_empty,
    };
    editor.vim.selection_changed(&[picked(1, 2, false)]);
    assert_eq!(editor.keys("l").selected(), "bcd");
    editor.vim.selection_changed(&[picked(3, 3, true)]);
    assert_eq!(editor.vim.mode(), Mode::Normal);
}

#[test]
fn the_label_shows_the_command_being_typed() {
    let mut editor = Editor::new("|a b c d");
    assert_eq!(editor.keys("2d3").vim.label(), "NORMAL 2d3");
    editor.keys("w");
    assert_eq!(editor.vim.label(), "NORMAL");
    assert_eq!(editor.keys("i").vim.label(), "INSERT");
}

#[test]
fn searching() {
    let mut editor = Editor::new("|foo bar Foo foobar");
    editor.keys("/");
    assert!(editor.search("foo"));
    assert_eq!(editor.marked(), "foo bar |Foo foobar");
    assert_eq!(editor.keys("n").marked(), "foo bar Foo |foobar");
    assert_eq!(editor.keys("n").marked(), "|foo bar Foo foobar");
    assert_eq!(editor.keys("N").marked(), "foo bar Foo |foobar");
    editor.keys("?");
    assert!(editor.search("Foo"));
    assert_eq!(editor.marked(), "foo bar |Foo foobar");
    editor.keys("/");
    assert!(!editor.search("none"));

    let mut editor = Editor::new("|foo bar baz");
    editor.keys("d/");
    assert!(editor.search("baz"));
    assert_eq!(editor.marked(), "|baz");
    assert_eq!(editor.vim.label(), "NORMAL");

    check(&[
        ("|foo foobar foo", "*", "foo foobar |foo"),
        ("foo foobar f|oo", "#", "|foo foobar foo"),
    ]);
}

#[test]
fn folded_lines_are_skipped() {
    let is_hidden = |line| line == 1 || line == 2;
    let mut editor = Editor::new("|a\nb\nc\nd");
    let outcome = editor.view(|vim, view, shared| {
        let view = View {
            is_hidden: Some(&is_hidden),
            ..*view
        };
        vim.press(Key::Char('j'), &view, shared)
    });
    assert_eq!(outcome, Outcome::Select(vec![(6..6, false)]));
}

#[test]
fn other_keys_are_left_to_the_key_map() {
    let mut editor = Editor::new("|a");
    let pass = |editor: &mut Editor, key| {
        editor.view(|vim, view, shared| vim.press(key, view, shared)) == Outcome::Pass
    };
    assert!(pass(&mut editor, Key::Ctrl('j')));
    assert!(pass(&mut editor, Key::Escape));
    editor.keys("i");
    assert!(pass(&mut editor, Key::Char('d')));
    assert!(pass(&mut editor, Key::Enter));
}

#[test]
fn vertical_motions_keep_the_visual_column() {
    check(&[
        // 全角は 2 桁、タブは次の区切りまで。
        ("日本|語\nabcdef", "j", "日本語\nabcd|ef"),
        ("abcd|ef\n日本語", "j", "abcdef\n日本|語"),
        ("abc|def\n日本語\nabcdef", "jj", "abcdef\n日本語\nabc|def"),
        ("\t|a\nabcdef", "j", "\ta\nabcd|ef"),
        ("ab|cdef\n\ta", "j", "abcdef\n|\ta"),
        ("한|국\nabcd", "j", "한국\nab|cd"),
    ]);
}

#[test]
fn the_end_of_a_line_in_the_visual_mode_includes_the_line_break() {
    check(&[
        ("a|bc\ndef", "v$d", "a|def"),
        ("a|bc\r\ndef", "v$d", "a|def"),
        ("a|bc\ndef\ng", "v$jd", "a|g"),
        ("a|bc\ndef", "v$hd", "|a\ndef"),
        ("a|bc", "v$d", "|a"),
        ("a|bc\ndef", "d$", "|a\ndef"),
    ]);
}

#[test]
fn brackets_in_strings_and_comments_are_not_counted() {
    let cases = [
        ("|f(\")\", a)", "%", "f(\")\", a|)"),
        ("f(a, \"(\"|)", "%", "f|(a, \"(\")"),
        ("f(|a, /* ) */ b)", "di(", "f(|)"),
        ("f(\"(a |b)\")", "di(", "f(\"(|)\")"),
        ("f(\"a |b\", c)", "di(", "f(|)"),
        ("f(\"|(a)\")", "%", "f(\"(a|)\")"),
        ("// |(a)", "%", "// (a|)"),
    ];
    for (before, keys, after) in cases {
        let mut editor = Editor::new(before);
        editor.language = "rust";
        assert_eq!(editor.keys(keys).marked(), after, "{before:?} で {keys}");
    }
}

#[test]
fn registers_keep_what_was_yanked_and_deleted() {
    check(&[
        ("|foo bar", "\"aywwP", "foo foo| bar"),
        ("|foo bar", "\"aywdw\"aP", "foo| bar"),
        // 大文字は、後ろに足す。
        ("|a\nb\n", "\"ayyj\"Ayy\"ap", "a\nb\n|a\nb\n"),
        ("|a\nb\n", "\"ayyx\"0P", "|\nb\n"),
        // 消しても `"0` は残り、消した行は新しい順に番号が付く。
        ("|a\nb\nc\n", "yyjdd\"0P", "a\n|a\nc\n"),
        ("|a\nb\nc\n", "dddd\"2P", "|a\nc\n"),
        ("|abc", "xl\"-p", "bc|a"),
        ("|a b", "ywl\"_dlP", "aa| b"),
        ("|ab", "\"!xx", "|"),
    ]);
}

#[test]
fn the_clipboard_is_used_only_when_asked_or_synced() {
    let mut editor = Editor::new("|a b");
    editor.keys("yw");
    assert_eq!(editor.clipboard, None);
    editor.keys("\"+yiw");
    assert_eq!(editor.clipboard.as_deref(), Some("a"));
    editor.clipboard = Some("x\n".to_owned());
    assert_eq!(editor.keys("\"*p").marked(), "a b\n|x");

    let mut editor = Editor::new("|a\nb");
    editor.shared.registers.is_synced = true;
    editor.keys("yy");
    assert_eq!(editor.clipboard.as_deref(), Some("a\n"));
    editor.clipboard = Some("z".to_owned());
    assert_eq!(editor.keys("p").marked(), "a|z\nb");
    // 名前を付ければ、クリップボードには入れない。
    editor.keys("\"adl");
    assert_eq!(editor.clipboard.as_deref(), Some("z"));
}

#[test]
fn the_standard_keys_use_the_clipboard() {
    let mut editor = Editor::new("|ab\ncd\n");
    let using = |editor: &mut Editor, using| {
        let outcome = editor.view(|vim, view, shared| vim.use_clipboard(using, view, shared));
        let passes = outcome == Outcome::Pass;
        editor.apply(outcome);
        !passes
    };
    assert!(!using(&mut editor, Clipboard::Copy));
    editor.keys("V");
    assert!(using(&mut editor, Clipboard::Copy));
    assert_eq!(editor.clipboard.as_deref(), Some("ab\n"));
    assert_eq!(editor.vim.label(), "VISUAL LINE");
    assert!(using(&mut editor, Clipboard::Cut));
    assert_eq!(editor.marked(), "|cd\n");
    editor.keys("j");
    assert!(using(&mut editor, Clipboard::Paste));
    assert_eq!(editor.marked(), "|ab\ncd\n");
    editor.keys("i");
    assert!(!using(&mut editor, Clipboard::Paste));
}

#[test]
fn every_cursor_runs_the_command() {
    check(&[
        ("|ab\n|cd", "l", "a|b\nc|d"),
        ("|ab cd\n|ef gh", "dw", "|cd\n|gh"),
        ("|ab cd\n|ef gh", "cwx␛", "|x cd\n|x gh"),
        ("|a\n|b\nc\n", "dd", "|c\n"),
        ("|a b\n|c d", "ywwP", "a a| b\nc c| d"),
        ("|a b\n|c d", "vld", "|b\n|d"),
        ("|a\n|b", "ox␛", "a\n|x\nb\n|x"),
        // 同じ行に行うものは、1 度だけ。
        ("|ab |cd\nx", "dd", "|x"),
        // 対象のないカーソルには、文字を入れない。
        ("(|a)\n|b", "ci(x␛", "(|x)\nb"),
        ("|ab\n|cd", "␛x", "|b\ncd"),
    ]);
}
