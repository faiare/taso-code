use std::path::Path;

use super::pattern::PatternError;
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
    /// 尋ねられているコマンドの、打っている途中の文字。
    command: Option<String>,
    /// 検索する、打っている途中の文字。
    typed: String,
    message: Option<Message>,
    jumps: Vec<usize>,
    places: Vec<Place>,
    /// 画面が頼まれたこと。
    asked_for: Vec<Outcome>,
    screen: Option<(usize, usize)>,
    /// 折り返す幅（文字）。
    wrap: Option<usize>,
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
            command: None,
            typed: String::new(),
            message: None,
            jumps: Vec::new(),
            places: Vec::new(),
            asked_for: Vec::new(),
            screen: None,
            wrap: None,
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
        let text = &self.text;
        let wrap = self.wrap.unwrap_or(usize::MAX);
        let rows = |at: usize, by: isize| {
            // 行ごとに `wrap` 文字ずつに分ける（ASCII だけ）。
            let mut rows = Vec::new();
            for line in text.split_inclusive('\n') {
                let mut start = line.as_ptr() as usize - text.as_ptr() as usize;
                let end = start + line.trim_end_matches('\n').len();
                while end - start > wrap {
                    rows.push(start..start + wrap);
                    start += wrap;
                }
                rows.push(start..end);
            }
            let here = rows.iter().rposition(|row| row.start <= at).unwrap();
            let to = here.saturating_add_signed(by).min(rows.len() - 1);
            rows[to].clone()
        };
        let last = text
            .trim_end_matches('\n')
            .rfind('\n')
            .map_or(0, |ix| ix + 1);
        let view = View {
            path: Path::new("/a.txt"),
            screen: self.screen.unwrap_or((0, last)),
            rows: self.wrap.is_some().then_some(&rows),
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
        let was_insert = self.vim.insertion.is_some();
        self.message = self.vim.take_message().or(self.message.take());
        self.jumps.extend(self.vim.take_jump());
        self.places.extend(self.vim.take_place());
        match outcome {
            Outcome::Repeat { count } => {
                for step in self.vim.begin_repeat(count, &mut self.shared) {
                    let outcome = self.view(|vim, view, shared| vim.replay(&step, view, shared));
                    self.apply(outcome);
                }
                self.vim.end_repeat();
            }
            Outcome::Select(selections) => self.select(selections),
            Outcome::Change(change) => {
                for edit in change.edits.iter().rev() {
                    self.vim.text_edited(&edit.range, edit.text.len());
                    self.text.replace_range(edit.range.clone(), &edit.text);
                }
                let cursors = change.selections.into_iter().map(|range| (range, false));
                self.select(cursors.collect());
            }
            Outcome::AskSearch { forward } => self.asked = Some(forward),
            Outcome::AskCommand { input } => self.command = Some(input),
            Outcome::Pass | Outcome::Nothing | Outcome::Undo(_) | Outcome::Redo(_) => {}
            other => self.asked_for.push(other),
        }
        if self.vim.mode() == Mode::Insert && !was_insert {
            self.begin_insertion(false);
        }
    }

    fn begin_insertion(&mut self, is_moved: bool) {
        let cursors: Vec<usize> = self.selections.iter().map(cursors::cursor_of).collect();
        let text = |range: Range<usize>| self.text[range].to_owned();
        let insertion = Insertion::new(&cursors, self.text.len(), is_moved, text);
        self.vim.insertion_began(insertion);
    }

    fn submit(&mut self) {
        let result = if let Some(command) = self.command.take() {
            self.view(|vim, view, shared| vim.command(&command, view, shared))
        } else {
            let text = std::mem::take(&mut self.typed);
            let forward = self.asked.take().unwrap();
            self.view(|vim, view, shared| vim.search(&text, forward, view, shared))
        };
        match result {
            Ok(outcome) => self.apply(outcome),
            Err(message) => self.message = Some(message),
        }
    }

    /// 挿入モードで、すべてのカーソルに文字を入れる。
    fn insert(&mut self, text: &str) {
        let mut cursors: Vec<usize> = self.selections.iter().map(cursors::cursor_of).collect();
        for ix in 0..cursors.len() {
            let at = cursors[ix];
            self.text.insert_str(at, text);
            self.vim.text_edited(&(at..at), text.len());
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

    /// 文字を順に打つ。挿入モードでは本文に入る。`␛` は Esc、`⏎` は Enter、`⌃` は Ctrl。
    fn keys(&mut self, keys: &str) -> &mut Self {
        let mut keys = keys.chars();
        while let Some(char) = keys.next() {
            match char {
                '⏎' if self.command.is_some() || self.asked.is_some() => self.submit(),
                _ if self.command.is_some() => self.command.as_mut().unwrap().push(char),
                _ if self.asked.is_some() => self.typed.push(char),
                '⌃' => {
                    self.key(Key::Ctrl(keys.next().unwrap()));
                }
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
        self.try_search(text).is_ok()
    }

    fn try_search(&mut self, text: &str) -> Result<(), Message> {
        let forward = self.asked.take().expect("a search was asked for");
        let outcome = self.view(|vim, view, shared| vim.search(text, forward, view, shared))?;
        self.apply(outcome);
        Ok(())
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
        ("|ab\ncd", "dqqx", "|b\ncd"),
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

/// `pattern` に一致する所を `[` と `]` で囲む。
#[track_caller]
fn matched(pattern: &str, text: &str) -> String {
    let pattern =
        Pattern::parse(pattern, None).unwrap_or_else(|error| panic!("{pattern}: {error:?}"));
    let mut marked = text.to_owned();
    for range in pattern.matches(text, 100).into_iter().rev() {
        marked.insert(range.end, ']');
        marked.insert(range.start, '[');
    }
    marked
}

#[test]
fn patterns_are_written_like_vim() {
    let cases = [
        (r"a\+b", "aab a+b", "[aab] a+b"),
        ("a+b", "aab a+b", "aab [a+b]"),
        (r"\(ab\)\{2}", "ab abab", "ab [abab]"),
        ("(a|b)", "(a|b) a", "[(a|b)] a"),
        (r"a\|b", "a|b", "[a]|[b]"),
        (r"\v(a|b)+c", "abc (a|b)", "[abc] (a|b)"),
        (r"\Va.*", "a.* abc", "[a.*] abc"),
        (r"\Ma.\.", "a.b abc", "[a.b] abc"),
        ("*a", "*a a", "[*a] a"),
        (r"^a\|b$", "aab\nb", "[a]a[b]\n[b]"),
        ("a^b$c", "a^b$c", "[a^b$c]"),
        (r"\<foo\>", "foo food をfooに", "[foo] food を[foo]に"),
        (r"\<日本\>", "日本語", "[日本]語"),
        (r"\d\{-1,}", "123", "[1][2][3]"),
        (r"\s\+$", "a \t\nb", "a[ \t]\nb"),
        ("[^a]*", "ab\ncd", "a[b]\n[cd]"),
        ("[]x]", "a]x", "a[]][x]"),
        ("[a", "[a", "[[a]"),
        ("[[:digit:]a-c]", "1b-", "[1][b]-"),
        (r"a\nb", "a\nb", "[a\nb]"),
        (r"a\_s*b", "a \n b", "[a \n b]"),
        (r"\w.*", "日 a.b\nc", "日 [a.b]\n[c]"),
        ("foo", "Foo foo", "[Foo] [foo]"),
        ("Foo", "Foo foo", "[Foo] foo"),
        (r"foo\C", "Foo foo", "Foo [foo]"),
        (r"Foo\c", "Foo foo", "[Foo] [foo]"),
        // `\S` の大文字は、区別の印にしない。
        (r"\Soo", "Foo foo", "[Foo] [foo]"),
        ("a/b", "a/b", "[a/b]"),
        (r"a\/b", "a/b", "[a/b]"),
        ("a.$", "ab\r\nac", "[ab]\r\n[ac]"),
    ];
    for (pattern, text, expected) in cases {
        assert_eq!(matched(pattern, text), expected, "{pattern}");
    }
}

#[test]
fn patterns_that_cannot_be_used_are_told() {
    let error = |pattern| Pattern::parse(pattern, None).err();
    let unsupported = |part: &str| Some(PatternError::Unsupported(part.to_owned()));
    assert_eq!(error(r"a\zsb"), unsupported(r"\zs"));
    assert_eq!(error(r"\(a\)\1"), unsupported(r"\1"));
    assert_eq!(error(r"a\@=b"), unsupported(r"\@="));
    assert_eq!(error(r"\(a"), Some(PatternError::Invalid));
    assert_eq!(error(r"a\{2"), Some(PatternError::Invalid));
    assert_eq!(
        error(r"\v((a{1000}){1000}){1000}"),
        Some(PatternError::TooComplex)
    );
}

#[test]
fn searching_with_a_pattern_and_the_history() {
    let mut editor = Editor::new("|ab\nfoo1\nfoo22\n");
    editor.keys("/");
    assert!(editor.search(r"\d\+$"));
    assert_eq!(editor.marked(), "ab\nfoo|1\nfoo22\n");
    assert_eq!(editor.keys("n").marked(), "ab\nfoo1\nfoo|22\n");
    assert_eq!(editor.keys("N").marked(), "ab\nfoo|1\nfoo22\n");
    // 空なら、前と同じもの。
    editor.keys("/");
    assert!(editor.search(""));
    assert_eq!(editor.marked(), "ab\nfoo1\nfoo|22\n");
    editor.keys("/");
    assert_eq!(editor.try_search("none"), Err(Message::NotFound));
    let searches = &editor.shared.searches;
    assert_eq!(searches.get("", 1), Some("none"));
    assert_eq!(searches.get("", 2), Some(r"\d\+$"));
    assert_eq!(searches.get("n", 2), None);

    // 行の終わりでの一致でも、同じ所に止まり続けない。
    let mut editor = Editor::new("|ab\ncd\nef");
    editor.keys("/");
    assert!(editor.search("$"));
    assert_eq!(editor.marked(), "a|b\ncd\nef");
    assert_eq!(editor.keys("n").marked(), "ab\nc|d\nef");
    assert_eq!(editor.keys("nn").marked(), "a|b\ncd\nef");
}

#[test]
fn a_heavy_search_in_a_large_text_is_given_up() {
    let text = format!("|{}", format!("{}\\n", "ab".repeat(30)).repeat(300_000));
    let mut editor = Editor::new(&text);
    let start = std::time::Instant::now();
    editor.keys("/");
    let result = editor.try_search(r"\v(a|b|ab)*(b|a|ba)*(ab|a)*c\d{200}");
    assert!(matches!(result, Err(Message::TooSlow | Message::NotFound)));
    // 上限の時間に、最後の区切りを調べ終える時間を足しても、十分に短い。
    assert!(start.elapsed() < std::time::Duration::from_secs(10));
}

#[test]
fn dot_repeats_the_last_change() {
    check(&[
        ("|abcd", "x.", "|cd"),
        ("|abcdef", "2x.", "|ef"),
        ("|abcdef", "x3.", "|ef"),
        // 新しい数は、次からも使う。
        ("|abcdefgh", "x3..", "|h"),
        ("|a b c d", "dw..", "|d"),
        ("|a b c d e", "2dw.", "|e"),
        ("|a\nb\nc\nd\n", "dd.", "|c\nd\n"),
        ("|foo bar", "cwx␛w.", "x |x"),
        ("|foo bar", "ciwxy␛w.", "xy x|y"),
        ("|a\nb", "Ax␛j.", "ax\nb|x"),
        ("|a\nb\n", "ox␛.", "a\nx\n|x\nb\n"),
        ("|(a) (b)", "ci(x␛f(.", "(x) (|x)"),
        ("|ab\ncd", "rxj.", "xb\n|xd"),
        ("|ab ab", "~w.", "Ab A|b"),
        ("|a,b,c", "dt,l.", ",|,c"),
        ("|a\nb\nc\n", "yyp.", "a\na\n|a\nb\nc\n"),
        ("|a\nb\nc\nd", "Jj", "a b\n|c\nd"),
        // 選んだ大きさを、カーソルから選び直す。
        ("|abcdef", "vld.", "|ef"),
        ("|a\nb\nc\nd\ne", "Vjd.", "|e"),
        ("|abc\nabc\nx", "vjd.", "|"),
        ("|ab\ncd\n", "veUj.", "AB\n|CD\n"),
        // 検索での範囲。
        ("|a x b x c", "d/x⏎l.", "x|x c"),
        // 写すことは、変更ではない。
        ("|ab cd", "xyw.", "| cd"),
        // 取り消しも、繰り返さない。
        ("|abcd", "xu.", "|cd"),
        ("|a", ".", "|a"),
        // `.` は繰り返しの後も、挿入した文字を覚えている。
        ("|a b c", "cwx␛w.w.", "x x |x"),
        // 番号の付いたレジスタは、次へ進む。
        ("|a\nb\nc\n", "dddd\"1p.", "c\nb\n|a\n"),
        // すべてのカーソルで繰り返す。
        ("|a b\n|a b", "cwx␛w.", "x |x\nx |x"),
    ]);
}

#[test]
fn an_insertion_is_repeated_with_what_was_erased_and_closed() {
    // 前の文字を消してから打ち、閉じ括弧が後ろに入った挿入。
    let mut editor = Editor::new("ab|\ncd\n");
    editor.keys("A");
    let end = editor.cursor();
    editor.text.replace_range(end - 1..end, "(x)");
    editor.selections = vec![(end + 1..end + 1, false)];
    editor.keys("␛j.");
    assert_eq!(editor.marked(), "a(x)\nc(|x)\n");

    // 途中でカーソルを動かしたら、その後に打った文字だけ。
    let mut editor = Editor::new("|ab\ncd\n");
    editor.keys("ix");
    editor.selections = vec![(3..3, false)];
    editor.begin_insertion(true);
    editor.keys("y␛j.");
    assert_eq!(editor.marked(), "xaby\nc|yd\n");
}

#[test]
fn lines_are_indented_and_reformatted() {
    check(&[
        ("|a\n\nb\n", ">j.", "        |a\n\nb\n"),
        ("|a\nb\nc\n", ">jj.", "    a\n        |b\n    c\n"),
        ("|a\nb\nc\n", "2>>", "    |a\n    b\nc\n"),
        ("      |a\n", "<<", "  |a\n"),
        ("  |a\n", "<<", "|a\n"),
        ("\t  |a\n", "<<", "  |a\n"),
        ("|a\nb\n", "Vj2>", "        |a\n        b\n"),
        (
            "|a\nb\n",
            "Vj2>.",
            "                |a\n                b\n",
        ),
        ("f {\n|a\nb\n}\n", ">i{", "f {\n    |a\n    b\n}\n"),
        ("|a\n  b\n", ">G", "    |a\n      b\n"),
    ]);
    let mut editor = Editor::new("a\n|b\nc\nd\n");
    editor.keys("=j==ggVG=");
    assert_eq!(
        editor.asked_for,
        [
            Outcome::Reformat(2..5),
            Outcome::Reformat(2..3),
            Outcome::Reformat(0..7)
        ]
    );
}

#[test]
fn a_block_is_selected_and_changed() {
    check(&[
        ("a|bcd\nabcd\nabcd", "⌃vjld", "a|d\nad\nabcd"),
        ("a|bcd\na\nabcd", "⌃vjjld", "a|d\na\nad"),
        ("abc|d\nabcd", "⌃vjhd", "a|b\nab"),
        ("a|bcd\na\nabcdef", "⌃vjj$d", "|a\na\na"),
        ("a|b\nab", "⌃vjIx␛", "a|xb\naxb"),
        ("a|b\n\nab", "⌃vjjI--␛", "a|--b\n\na--b"),
        ("a|b\na\nabc", "⌃vjjAx␛", "ab|x\na x\nabxc"),
        ("a|b\na\nabc", "⌃vjj$Ax␛", "ab|x\nax\nabcx"),
        ("a|bc\nabc", "⌃vjcxy␛", "a|xyc\naxyc"),
        ("a|bcd\nabcd", "⌃vjCx␛", "a|x\nax"),
        ("a|bc\nabc", "⌃vjrx", "a|xc\naxc"),
        ("a|bc\nabc", "⌃vjlU", "a|BC\naBC"),
        ("a|bc\nabc", "⌃vj>", "a|    bc\na    bc"),
        ("a|   bc\na  bc", "⌃vj<", "a|bc\nabc"),
        // 写した矩形は、同じ桁に入れる。
        ("|abc\nabc\n", "⌃vjy$p", "abc|a\nabca\n"),
        ("|abc\nabc\n", "⌃vjlyP", "|ababc\nababc\n"),
        ("|ab\nab\nxyz\nx", "⌃vjyG$p", "ab\nab\nxyz\nx|a\n a"),
        ("|ab\nc\nxyz\nxyz", "⌃vj$yjjp", "ab\nc\nx|abyz\nxc yz"),
        ("|a\nab\nab", "yiwj⌃vjp", "a\n|ab\nab"),
        ("|x\nab\nab", "yiwj⌃vjp", "x\n|xb\nxb"),
        // 桁は、見た目の幅で合わせる。
        ("|あb\nabc", "⌃vjd", "|b\nc"),
        ("a|b\ncd", "⌃vjod␛", "|a\nc"),
        ("a|bc\nabc", "⌃vjlOd", "|a\na"),
        ("a|bc\nabc\nabc", "⌃vjd.", "|a\na\nabc"),
    ]);
    let mut editor = Editor::new("a|bcd\n\nabcd");
    editor.keys("⌃vjjl");
    assert_eq!(editor.vim.label(), "VISUAL BLOCK");
    let ranges: Vec<_> = editor
        .selections
        .iter()
        .map(|(range, _)| range.clone())
        .collect();
    assert_eq!(ranges, [7..9, 1..3]);
    editor.keys("⌃v");
    assert_eq!(editor.vim.label(), "NORMAL");
    assert_eq!(editor.marked(), "abcd\n\nab|cd");
    editor.keys("⌃vkkVy");
    assert_eq!(
        editor.shared.registers.read(None, || None).text.as_ref(),
        "abcd\n\nabcd\n"
    );
}

#[test]
fn marks_follow_the_edits() {
    check(&[
        ("a |b\nc\n", "majx`a", "a |b\n\n"),
        ("a\n  b|c\nd\n", "majx'a", "a\n  |bc\n\n"),
        ("a\nb|c\n", "maggOx␛`a", "x\na\nb|c\n"),
        ("a\n|b\nc\nd\n", "maGd'a", "|a\n"),
        ("a |b c", "ma0d`a", "|b c"),
        ("|a\nb\nc\n", "G''", "|a\nb\nc\n"),
        ("|a\nb\nc\n", "G''''", "a\nb\n|c\n"),
        ("|a b c", "wxgg`.", "a | c"),
        ("|a b c", "wyw0`]", "a b| c"),
        ("|abc\nabc\n", "vjy`>", "abc\n|abc\n"),
        ("a|bcd", "vly$gvd", "a|d"),
        ("|a\nb\nc\n", "Vj␛Ggvd", "|c\n"),
        ("a|bc\nabc", "⌃vj␛gggvd", "a|c\nac"),
        ("|a\nb", "V:s/a/x/⏎", "|x\nb"),
    ]);
    let mut editor = Editor::new("|abc");
    editor.keys("'x");
    assert_eq!(editor.message, Some(Message::NoMark('x')));

    let mut editor = Editor::new("a\nb|c");
    editor.keys("mA0'A");
    assert_eq!(editor.marked(), "a\n|bc");
    let mark = editor.shared.file_marks.get_mut(&'A').unwrap();
    assert_eq!((mark.line, mark.column), (1, 1));
    mark.path = "/other".into();
    editor.keys("`A");
    let expected = Outcome::OpenMark {
        name: 'A',
        line: false,
    };
    assert_eq!(editor.asked_for, [expected]);
}

#[test]
fn moving_far_away_is_a_jump() {
    let mut editor = Editor::new("|a (b)\nc\n\nd a\n");
    editor.keys("G");
    assert_eq!(editor.jumps, [0]);
    editor.keys("ggjkwb");
    assert_eq!(editor.jumps, [0, 9]);
    editor.keys("}/b⏎*:2⏎");
    assert_eq!(editor.jumps, [0, 9, 0, 8, 3]);
    editor.keys("⌃o3⌃i\tgd");
    let act = |action, times| Outcome::Act { action, times };
    assert_eq!(
        editor.asked_for,
        [
            act(Action::Back, 1),
            act(Action::Forward, 3),
            act(Action::Forward, 1),
            act(Action::GoToDefinition, 1)
        ]
    );
}

#[test]
fn the_screen_is_used_and_moved() {
    let mut editor = Editor::new("0\n1\n|2\n3\n4\n5\n6\n");
    editor.screen = Some((2, 10));
    let mut at = |keys: &str| {
        editor.keys(keys);
        editor.text[editor.cursor()..=editor.cursor()].to_owned()
    };
    assert_eq!(at("H"), "1");
    assert_eq!(at("L"), "5");
    assert_eq!(at("M"), "3");
    assert_eq!(at("2H"), "2");
    assert_eq!(at("2L"), "4");
    assert_eq!(at("zzztzb"), "4");
    assert_eq!(at("6zz"), "5");
    assert_eq!(at("2z⏎"), "1");
    assert_eq!(
        editor.places,
        [
            Place::Center,
            Place::Top,
            Place::Bottom,
            Place::Center,
            Place::Top
        ]
    );
    editor.keys("⌃e3⌃y");
    assert_eq!(editor.asked_for, [Outcome::Scroll(1), Outcome::Scroll(-3)]);
    // 見えなくなったカーソルは、見える行に移る。
    editor.screen = Some((6, 12));
    let outcome = editor.view(|vim, view, _| vim.stay_on_screen(view));
    editor.apply(outcome);
    assert_eq!(editor.marked(), "0\n1\n2\n|3\n4\n5\n6\n");
}

#[test]
fn wrapped_rows_are_moved_by_gj_and_gk() {
    let mut editor = Editor::new("a|bcdefgh\nij\n");
    editor.wrap = Some(3);
    let mut keys = |keys: &str| editor.keys(keys).marked();
    assert_eq!(keys("gj"), "abcd|efgh\nij\n");
    assert_eq!(keys("lgj"), "abcdefg|h\nij\n");
    assert_eq!(keys("gj"), "abcdefgh\ni|j\n");
    assert_eq!(keys("3gk"), "ab|cdefgh\nij\n");
    assert_eq!(keys("j"), "abcdefgh\ni|j\n");
    assert_eq!(keys("kdgj"), "ab|fgh\nij\n");
}

#[test]
fn sentences_and_tags_are_objects() {
    check(&[
        ("|One. Two!  Three", ")", "One. |Two!  Three"),
        ("|One. Two!  Three", "2)", "One. Two!  |Three"),
        ("One. Two!  Thr|ee", "((", "One. |Two!  Three"),
        ("|文です。次の文。", ")", "文です。|次の文。"),
        ("|a.b c.\n\nNext.", "))", "a.b c.\n\n|Next."),
        ("One. T|wo. Three.", "dis", "One. | Three."),
        ("One. T|wo. Three.", "das", "One. |Three."),
        ("One. Two. Th|ree.", "das", "One. Two|."),
        ("|One. Two. Three.", "d2as", "|Three."),
        ("<p>a <b>x|y</b> c</p>", "dit", "<p>a <b>|</b> c</p>"),
        ("<p>a <b>x|y</b> c</p>", "dat", "<p>a | c</p>"),
        ("<p>a <b>x|y</b> c</p>", "d2it", "<p>|</p>"),
        ("<p>a <b>x|y</b> c</p>", "vititd", "<p>a | c</p>"),
        (
            "<a on={() => 1} t='>'><br>x|<i/></a>",
            "cit!␛",
            "<a on={() => 1} t='>'>|!</a>",
        ),
        ("<>|x</>", "dit", "<>|</>"),
        ("a |b c d", "d2aw", "a |d"),
        ("a |b c d", "d3iw", "a | d"),
        ("|aa b c d", "viwiwiwd", "| c d"),
        ("|a b c d", "vawawd", "|c d"),
        ("f(a, (b|, c))", "d2i(", "f(|)"),
        ("f(a, (b|, c))", "vi(i(d", "f(|)"),
        ("|a\n\nb\n\nc\n", "d2ap", "|c\n"),
    ]);
}

#[test]
fn commands_substitute_and_go_to_lines() {
    check(&[
        ("|a\nb\nc\n", ":3⏎", "a\nb\n|c\n"),
        ("|a\nb\nc\n", ":99⏎", "a\nb\n|c\n"),
        ("|a\nb\nc\n", ":$-1⏎", "a\n|b\nc\n"),
        ("|aa\naa\n", ":s/a/x/⏎", "|xa\naa\n"),
        ("|aa\naa\n", ":s/a/x/g⏎", "|xx\naa\n"),
        ("|aa\n  aA\n", ":%s/a/xy/gi⏎", "xyxy\n  |xyxy\n"),
        ("|a\na\na\n", ":2,3s/a/x⏎", "a\nx\n|x\n"),
        ("|a\na\na\n", "2:s/a/x⏎", "x\n|x\na\n"),
        ("|a\na\na\n", ":.,+1s/a/x⏎", "x\n|x\na\n"),
        ("|a\na\na\n", "Vj:s/a/x⏎", "x\n|x\na\n"),
        ("|a\na\na\n", "majj:'a,.s/a/x⏎", "x\nx\n|x\n"),
        (
            "|foo bar",
            ":s/\\(\\w\\+\\) \\(\\w\\+\\)/\\2 \\u\\1 [&]⏎",
            "|bar Foo [foo bar]",
        ),
        ("|foo bar", ":s/o\\+/\\U&\\E&⏎", "|fOOoo bar"),
        ("|a/b", ":s#/#\\/\\##⏎", "|a/#b"),
        ("|a/b", ":s/\\//\\/\\/⏎", "|a//b"),
        ("|a,b", ":s/,/\\r/⏎", "|a\nb"),
        ("|a\nb\n", ":%s/\\n/,/⏎", "a,|b,"),
        ("|a\nb\n", ":%s/^/- /⏎", "- a\n|- b\n"),
        ("|a\r\nb\r\n", ":%s/$/;/⏎", "a;\r\n|b;\r\n"),
        // 空のパターンは、最後の検索。空の `:s` は、前の置換。
        ("|a b\na b\n", "/b⏎:%s//x/⏎", "a x\n|a x\n"),
        ("|aa\naa\n", ":s/a/x/⏎j:s⏎", "xa\n|xa\n"),
    ]);
}

#[test]
fn commands_are_passed_on_and_unknown_ones_are_told() {
    let mut editor = Editor::new("|a\n");
    editor.keys(":w⏎:q⏎:q!⏎:wq⏎:x⏎:e src/a b.rs⏎");
    let edit = Command::Edit {
        path: "src/a b.rs".to_owned(),
    };
    let expected = [
        Command::Write,
        Command::Quit { force: false },
        Command::Quit { force: true },
        Command::WriteQuit,
        Command::WriteQuit,
        edit,
    ];
    assert_eq!(editor.asked_for, expected.map(Outcome::Run));
    let mut told = |command: &str| {
        editor.keys(command);
        editor.message.take()
    };
    let unknown = |command: &str| Some(Message::UnknownCommand(command.to_owned()));
    assert_eq!(told(":foo⏎"), unknown("foo"));
    assert_eq!(told(":!ls⏎"), unknown("!ls"));
    assert_eq!(told(":%w⏎"), unknown("%w"));
    assert_eq!(
        told(":w b.txt⏎"),
        Some(Message::Arguments("b.txt".to_owned()))
    );
    assert_eq!(told(":e⏎"), Some(Message::NoFileName));
    assert_eq!(told(":s/a/b/c⏎"), Some(Message::UnknownFlag('c')));
    assert_eq!(told(":s/z/b/⏎"), Some(Message::NotFound));
    assert_eq!(told(":'z,.s/a/b/⏎"), Some(Message::NoMark('z')));
    assert_eq!(editor.shared.commands.get("", 1), Some("'z,.s/a/b/"));
    editor.keys("/a⏎");
    assert!(editor.shared.highlights);
    editor.keys(":noh⏎");
    assert!(!editor.shared.highlights);
}

#[test]
fn many_substitutions_are_one_edit_and_heavy_ones_are_given_up() {
    let lines = 50_000;
    let mut editor = Editor::new(&format!("|{}", "a b\n".repeat(lines)));
    let start = std::time::Instant::now();
    editor.keys(":%s/b/cc/⏎");
    assert_eq!(editor.text, "a cc\n".repeat(lines));
    assert_eq!(editor.cursor(), 5 * (lines - 1));
    assert!(start.elapsed() < std::time::Duration::from_secs(10));

    let line = format!("{}\n", "ab".repeat(2000));
    let mut editor = Editor::new(&format!("|{}", line.repeat(2000)));
    let before = editor.text.clone();
    editor.keys(":%s/\\v(a|b|ab)*(b|a|ba)*(ab|a)*c\\d{200}/x/⏎");
    let told = editor.message.take();
    assert!(matches!(told, Some(Message::TooSlow | Message::NotFound)));
    assert_eq!(editor.text, before);
}

#[test]
fn a_long_line_is_searched_as_far_as_the_pattern_allows() {
    let reach = |pattern: &str| Pattern::parse(pattern, None).unwrap().reach;
    assert_eq!(reach("foo.bar\\."), reach(".*"));
    assert_eq!(reach("foo(bar)"), usize::MAX);
    assert!(reach(r#"\v(\w+)\s*\=\s*"([^"]*)"|<if>"#) > reach(r"\v[ab]*a[ab]{900}"));

    let line = "ab".repeat(100_000);
    let mut editor = Editor::new(&format!("|{line}zz\nx"));
    editor.keys("/zz⏎");
    assert_eq!(editor.cursor(), line.len());
    editor.keys("/\\v[ab]*a[ab]{900}[cd]⏎");
    assert_eq!(editor.message.take(), Some(Message::TooSlow));
    editor.keys(":s/\\v[ab]*a[ab]{900}[cd]/x/⏎");
    assert_eq!(editor.message.take(), Some(Message::TooSlow));
}
