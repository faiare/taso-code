//! レジスタ。写した文字と消した文字を、名前ごとに持つ。

use std::collections::{HashMap, VecDeque};
use std::rc::Rc;

/// `"1` から `"9` までに残す、消した行の合計の大きさ（バイト）。大きな削除を続けてもメモリを使い続けない。
const HISTORY_BYTES: usize = 4 * 1024 * 1024;
const HISTORY_LEN: usize = 9;

/// 写した範囲の形。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Kind {
    #[default]
    Char,
    /// 行ごと。文字は改行で終わる。
    Line,
    /// 矩形。文字は、行を改行で区切ったもの。
    Block,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Register {
    pub text: Rc<str>,
    pub kind: Kind,
    /// 複数のカーソルで写したときの、カーソルごとの文字（前から順）。
    pub pieces: Rc<[Rc<str>]>,
}

impl Register {
    pub fn new(text: &str, kind: Kind) -> Self {
        Self {
            text: text.into(),
            kind,
            pieces: Rc::default(),
        }
    }

    /// 複数のカーソルで写したものを 1 つにまとめる。
    pub fn joined(pieces: &[Self]) -> Self {
        let is_line = pieces.iter().all(|piece| piece.kind == Kind::Line);
        let texts: Vec<&str> = pieces.iter().map(|piece| &*piece.text).collect();
        Self {
            text: texts.join(if is_line { "" } else { "\n" }).into(),
            kind: if is_line { Kind::Line } else { Kind::Char },
            pieces: pieces.iter().map(|piece| piece.text.clone()).collect(),
        }
    }

    /// `count` 個のカーソルのうち、前から `ix` 番目に入れるもの。
    pub fn piece(&self, ix: usize, count: usize) -> Self {
        if count > 1 && self.pieces.len() == count {
            Self {
                text: self.pieces[ix].clone(),
                kind: self.kind,
                pieces: Rc::default(),
            }
        } else {
            self.clone()
        }
    }

    fn append(&mut self, more: &Self) {
        let mut text = self.text.to_string();
        if self.kind == Kind::Line || more.kind == Kind::Line {
            if !text.is_empty() && !text.ends_with('\n') {
                text.push('\n');
            }
            text.push_str(&more.text);
            if !text.ends_with('\n') {
                text.push('\n');
            }
            self.kind = Kind::Line;
        } else {
            text.push_str(&more.text);
        }
        self.text = text.into();
        self.pieces = Rc::default();
    }
}

/// レジスタに入れる理由。どの番号に残すかが違う。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    Yank,
    Delete,
}

/// すべてのレジスタ。
#[derive(Default)]
pub struct Registers {
    /// 名前を付けずに入れるもの。
    unnamed: Register,
    /// `"a` から `"z`。
    named: HashMap<char, Register>,
    /// `"0`。最後に写したもの。
    yanked: Register,
    /// `"1` から `"9`。消した行の、新しい順。
    deleted: VecDeque<Register>,
    /// `"-`。行をまたがずに消したもの。
    small: Register,
    /// クリップボードに入れたもの。クリップボードの文字と同じ間、形を覚えておく。
    clipboard: Register,
    /// 名前を付けない読み書きも、クリップボードに対して行うか。
    pub is_synced: bool,
    /// クリップボードに入れる文字。画面の側が取り出す。
    outgoing: Option<Rc<str>>,
}

fn is_clipboard(name: char) -> bool {
    matches!(name, '+' | '*')
}

impl Registers {
    /// `"` の後に打てる名前か。
    pub fn is_name(name: char) -> bool {
        name.is_ascii_alphanumeric() || matches!(name, '"' | '-' | '_' | '+' | '*' | '/')
    }

    /// `name` の中身。`read_clipboard` は、クリップボードを使うときだけ呼ぶ。
    pub fn read(
        &self,
        name: Option<char>,
        read_clipboard: impl FnOnce() -> Option<String>,
    ) -> Register {
        match name.unwrap_or('"') {
            '"' if !self.is_synced => self.unnamed.clone(),
            '"' | '+' | '*' => {
                let text = read_clipboard().unwrap_or_default();
                if *text == *self.clipboard.text {
                    return self.clipboard.clone();
                }
                let kind = if text.ends_with('\n') {
                    Kind::Line
                } else {
                    Kind::Char
                };
                Register::new(&text, kind)
            }
            '0' => self.yanked.clone(),
            '-' => self.small.clone(),
            digit @ '1'..='9' => {
                let ix = digit as usize - '1' as usize;
                self.deleted.get(ix).cloned().unwrap_or_default()
            }
            letter => self
                .named
                .get(&letter.to_ascii_lowercase())
                .cloned()
                .unwrap_or_default(),
        }
    }

    /// 写すか消した文字を `name` に入れる。
    pub fn write(&mut self, name: Option<char>, register: Register, origin: Origin) {
        match name.filter(|name| *name != '"') {
            // 何も残さずに消す。
            Some('_') => return,
            Some(name) if is_clipboard(name) => self.send_to_clipboard(&register),
            Some(name) if name.is_ascii_uppercase() => {
                let named = self.named.entry(name.to_ascii_lowercase()).or_default();
                named.append(&register);
                self.unnamed = named.clone();
                return;
            }
            Some(name) if name.is_ascii_lowercase() => {
                self.named.insert(name, register.clone());
            }
            _ => {
                match origin {
                    Origin::Yank => self.yanked = register.clone(),
                    Origin::Delete if register.text.contains('\n') => {
                        self.remember_deleted(register.clone());
                    }
                    Origin::Delete => self.small = register.clone(),
                }
                if self.is_synced {
                    self.send_to_clipboard(&register);
                }
            }
        }
        self.unnamed = register;
    }

    fn remember_deleted(&mut self, register: Register) {
        self.deleted.push_front(register);
        self.deleted.truncate(HISTORY_LEN);
        let mut size = 0;
        let kept = self.deleted.iter().take_while(|register| {
            size += register.text.len();
            size <= HISTORY_BYTES
        });
        let kept = kept.count().max(1);
        self.deleted.truncate(kept);
    }

    fn send_to_clipboard(&mut self, register: &Register) {
        self.clipboard = register.clone();
        self.outgoing = Some(register.text.clone());
    }

    /// クリップボードに入れる文字があれば取り出す。
    pub fn take_outgoing(&mut self) -> Option<Rc<str>> {
        self.outgoing.take()
    }
}
