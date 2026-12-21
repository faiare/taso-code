//! アプリが使うアセット。
//!
//! gpui-kit の既定の `Assets` に、ファイルの種類を表すアイコンだけを足す。
//! Lucide のアイコンを丸ごと埋め込む `AllAssets` は、バイナリが 1 MiB 増えるので使わない。

use std::borrow::Cow;

use gpui_kit::{AssetSource, SharedString};

gpui_kit::assets::icon_assets!(
    FileTypeIcons,
    [
        FileArchive,
        FileBraces,
        FileCode,
        FileCog,
        FileImage,
        FileLock,
        FileMusic,
        FileSpreadsheet,
        FileTerminal,
        FileType,
        FileVideoCamera,
    ]
);

pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> gpui_kit::Result<Option<Cow<'static, [u8]>>> {
        if let Some(bytes) = FileTypeIcons.load(path)? {
            return Ok(Some(bytes));
        }
        gpui_kit::assets::Assets.load(path)
    }

    fn list(&self, path: &str) -> gpui_kit::Result<Vec<SharedString>> {
        let mut paths = gpui_kit::assets::Assets.list(path)?;
        paths.extend(FileTypeIcons.list(path)?);
        paths.sort();
        paths.dedup();
        Ok(paths)
    }
}
