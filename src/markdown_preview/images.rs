//! プレビューに出す画像。プロジェクトの中のファイルだけを、[`image_file`] の検査を通して読む。
//! 通信はしない。

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui_kit::component::text::TextViewState;
use gpui_kit::{App, AppContext as _, Context, ImageCacheError, RenderImage, SharedString, Task};

use super::MarkdownPreview;
use super::links::{self, Target};
use crate::image_file::{self, LoadedImage, Stamp};
use crate::localization::tr;

/// 1 つのプレビューが持つ画像の、展開した大きさの合計の上限。超えた分は代わりの文字を出す。
/// 部品は、見えていない画像も大きさを測るために求めるので、枚数の多い文書でメモリを使い切らない
/// ようにする。
const MAX_TOTAL_BYTES: usize = 256 * 1024 * 1024;

#[derive(Default)]
pub struct Images {
    entries: HashMap<SharedString, Entry>,
    /// 1 枚ずつ読む（まとめて展開すると、メモリを一度に使う）。
    loading: Option<Task<()>>,
}

struct Entry {
    /// 読むファイル。読まないもの（外部の URL など）は `None`。
    path: Option<PathBuf>,
    shown: Shown,
    /// 読む順番を待っているか。
    queued: bool,
}

enum Shown {
    Pending,
    Image(LoadedImage),
    Refused,
}

impl Images {
    /// 画像をすべて手放す。
    pub fn clear(&mut self, cx: &mut App) {
        self.loading = None;
        for (_, entry) in self.entries.drain() {
            entry.shown.release(cx);
        }
    }

    /// 本文が `text` に変わった。もう書かれていない画像を手放す。
    pub fn retain_used(&mut self, text: &str, cx: &mut App) {
        let unused: Vec<_> = self
            .entries
            .keys()
            .filter(|url| !text.contains(url.as_ref()))
            .cloned()
            .collect();
        for url in unused {
            if let Some(entry) = self.entries.remove(&url) {
                entry.shown.release(cx);
            }
        }
    }

    /// `is_touched` のファイルを読み直す。読み終えるまでは、前の画像を出しておく。
    pub fn reload(&mut self, is_touched: impl Fn(&Path) -> bool) {
        for entry in self.entries.values_mut() {
            entry.queued |= entry.path.as_deref().is_some_and(&is_touched);
        }
    }

    /// 展開した画像の大きさの合計。`except` は数えない。
    fn total_bytes(&self, except: &SharedString) -> usize {
        self.entries
            .iter()
            .filter(|(url, _)| *url != except)
            .map(|(_, entry)| match &entry.shown {
                Shown::Image(loaded) => decoded_bytes(&loaded.image),
                Shown::Pending | Shown::Refused => 0,
            })
            .sum()
    }
}

impl Shown {
    /// 描いた画像は GPUI のアトラスにも残るので、手放す。
    fn release(self, cx: &mut App) {
        if let Self::Image(loaded) = self {
            cx.drop_image(loaded.image, None);
        }
    }

    fn stamp(&self) -> Option<Stamp> {
        match self {
            Self::Image(loaded) => Some(loaded.stamp),
            Self::Pending | Self::Refused => None,
        }
    }
}

fn decoded_bytes(image: &RenderImage) -> usize {
    image.as_bytes(0).map_or(0, <[u8]>::len)
}

impl MarkdownPreview {
    /// `url` の画像。まだ読んでいなければ読み始めて `None` を返す。
    pub(super) fn image(
        &mut self,
        url: &SharedString,
        cx: &mut Context<Self>,
    ) -> Option<Result<Arc<RenderImage>, ImageCacheError>> {
        if !self.images.entries.contains_key(url) {
            let path = match Target::of(url) {
                Target::Relative { path, .. } => Some(links::join(&self.path, &path)),
                Target::Web(_) | Target::Anchor(_) | Target::Unsupported => None,
            };
            let entry = Entry {
                shown: if path.is_some() {
                    Shown::Pending
                } else {
                    Shown::Refused
                },
                queued: path.is_some(),
                path,
            };
            self.images.entries.insert(url.clone(), entry);
            self.load_next_image(cx);
        }
        match &self.images.entries.get(url)?.shown {
            Shown::Pending => None,
            Shown::Image(loaded) => Some(Ok(loaded.image.clone())),
            Shown::Refused => Some(Err(ImageCacheError::Asset(
                tr!(
                    "プレビューに出せない画像",
                    "This image cannot be shown in the preview",
                    "미리 보기에 표시할 수 없는 이미지"
                )
                .into(),
            ))),
        }
    }

    /// 待っている画像を 1 枚読む。読み終えたら次に進む。
    pub(super) fn load_next_image(&mut self, cx: &mut Context<Self>) {
        if self.images.loading.is_some() {
            return;
        }
        let Some((url, path, shown)) = self.images.entries.iter_mut().find_map(|(url, entry)| {
            let path = entry.path.clone().filter(|_| entry.queued)?;
            entry.queued = false;
            Some((url.clone(), path, entry.shown.stamp()))
        }) else {
            return;
        };
        let root = self.root.clone();
        self.images.loading = Some(cx.spawn(async move |this, cx| {
            let loaded = cx
                .background_spawn(async move {
                    // 読めない理由は、代わりの文字を出すだけなので区別しない。
                    let path = links::resolve(&root.ok_or(())?, &path).map_err(drop)?;
                    match shown {
                        Some(shown) => image_file::load_if_changed(&path, shown).map_err(drop),
                        None => image_file::load(&path).map(Some).map_err(drop),
                    }
                })
                .await;
            this.update(cx, |this, cx| {
                this.images.loading = None;
                this.show_image(&url, loaded, cx);
                this.load_next_image(cx);
            })
            .ok();
        }));
    }

    /// 読んだ結果を出す。`Ok(None)` は、前に読んだときから変わっていない。
    fn show_image(
        &mut self,
        url: &SharedString,
        loaded: Result<Option<LoadedImage>, ()>,
        cx: &mut Context<Self>,
    ) {
        let shown = match loaded {
            Ok(None) => return,
            Ok(Some(loaded))
                if self.images.total_bytes(url) + decoded_bytes(&loaded.image)
                    <= MAX_TOTAL_BYTES =>
            {
                Shown::Image(loaded)
            }
            Ok(Some(_)) | Err(()) => Shown::Refused,
        };
        // 読んでいる間に、本文から消えていれば要らない。
        let Some(entry) = self.images.entries.get_mut(url) else {
            return;
        };
        std::mem::replace(&mut entry.shown, shown).release(cx);
        // 部品は、画像の大きさが決まったことを知らないので、測り直させる。
        self.text
            .update(cx, TextViewState::invalidate_inline_layout);
    }
}
