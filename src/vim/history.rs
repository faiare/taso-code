//! 検索やコマンドの履歴。

const LIMIT: usize = 100;

#[derive(Default)]
pub struct History {
    /// 古い順。
    entries: Vec<String>,
}

impl History {
    /// 前にもあれば、最も新しいものにする。
    pub fn add(&mut self, entry: &str) {
        self.entries.retain(|old| old != entry);
        self.entries.push(entry.to_owned());
        if self.entries.len() > LIMIT {
            self.entries.remove(0);
        }
    }

    /// `typed` で始まるもののうち、`back` 個前のもの（1 が最も新しい）。
    pub fn get(&self, typed: &str, back: usize) -> Option<&str> {
        let mut entries = self.entries.iter().rev();
        let mut matching = entries.by_ref().filter(|entry| entry.starts_with(typed));
        matching.nth(back.checked_sub(1)?).map(String::as_str)
    }
}
