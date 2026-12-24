//! 開いているウィンドウ（ウェルカム画面とプロジェクト）の台帳と、閉じたあとにすることの判断。

use std::path::{Path, PathBuf};

use gpui_kit::WindowId;

/// ウィンドウが閉じたあとにすること。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AfterClose {
    Nothing,
    /// 最後のプロジェクトが閉じたので、ウェルカム画面に戻る。
    ShowWelcome,
    /// プロジェクトを開かずにウェルカム画面が閉じたので、アプリを終える。
    Quit,
}

#[derive(Default)]
pub struct WindowRegistry {
    welcome: Option<WindowId>,
    projects: Vec<(WindowId, PathBuf)>,
    /// 終了が決まった後は、ウィンドウが閉じても何もしない。
    quitting: bool,
}

impl WindowRegistry {
    pub fn welcome(&self) -> Option<WindowId> {
        self.welcome
    }

    pub fn set_welcome(&mut self, window: WindowId) {
        self.welcome = Some(window);
    }

    pub fn add_project(&mut self, window: WindowId, root: PathBuf) {
        self.projects.push((window, root));
    }

    /// `root` を開いているウィンドウ。
    pub fn project_window(&self, root: &Path) -> Option<WindowId> {
        self.projects
            .iter()
            .find(|(_, open)| open == root)
            .map(|(window, _)| *window)
    }

    /// `window` が開いているプロジェクト。
    pub fn project_root(&self, window: WindowId) -> Option<&Path> {
        self.projects
            .iter()
            .find(|(open, _)| *open == window)
            .map(|(_, root)| root.as_path())
    }

    pub fn is_quitting(&self) -> bool {
        self.quitting
    }

    pub fn start_quitting(&mut self) {
        self.quitting = true;
    }

    /// `window` が閉じたことを記録し、そのあとにすることを返す。
    pub fn closed(&mut self, window: WindowId) -> AfterClose {
        let was_welcome = self.welcome == Some(window);
        if was_welcome {
            self.welcome = None;
        }
        let projects_before = self.projects.len();
        self.projects.retain(|(open, _)| *open != window);
        let was_project = self.projects.len() < projects_before;

        if self.quitting || !self.projects.is_empty() {
            AfterClose::Nothing
        } else if was_welcome {
            AfterClose::Quit
        } else if was_project && self.welcome.is_none() {
            AfterClose::ShowWelcome
        } else {
            AfterClose::Nothing
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use gpui_kit::WindowId;

    use super::{AfterClose, WindowRegistry};

    fn id(n: u64) -> WindowId {
        WindowId::from(n)
    }

    #[test]
    fn closing_the_welcome_window_without_projects_quits() {
        let mut registry = WindowRegistry::default();
        registry.set_welcome(id(1));
        assert_eq!(registry.closed(id(1)), AfterClose::Quit);
        assert_eq!(registry.welcome(), None);
    }

    #[test]
    fn closing_the_welcome_window_after_opening_a_project_does_nothing() {
        let mut registry = WindowRegistry::default();
        registry.set_welcome(id(1));
        registry.add_project(id(2), PathBuf::from("/p"));
        assert_eq!(registry.closed(id(1)), AfterClose::Nothing);
    }

    #[test]
    fn closing_the_last_project_shows_the_welcome_window() {
        let mut registry = WindowRegistry::default();
        registry.add_project(id(2), PathBuf::from("/p"));
        registry.add_project(id(3), PathBuf::from("/q"));
        assert_eq!(registry.closed(id(2)), AfterClose::Nothing);
        assert_eq!(registry.closed(id(3)), AfterClose::ShowWelcome);
        assert_eq!(registry.project_window(Path::new("/q")), None);
    }

    #[test]
    fn closing_anything_while_quitting_does_nothing() {
        let mut registry = WindowRegistry::default();
        registry.set_welcome(id(1));
        registry.add_project(id(2), PathBuf::from("/p"));
        registry.start_quitting();
        assert_eq!(registry.closed(id(2)), AfterClose::Nothing);
        assert_eq!(registry.closed(id(1)), AfterClose::Nothing);
    }

    #[test]
    fn closing_an_unknown_window_does_nothing() {
        let mut registry = WindowRegistry::default();
        assert_eq!(registry.closed(id(9)), AfterClose::Nothing);
    }

    #[test]
    fn project_window_finds_the_window_of_a_root() {
        let mut registry = WindowRegistry::default();
        registry.add_project(id(2), PathBuf::from("/p"));
        assert_eq!(registry.project_window(Path::new("/p")), Some(id(2)));
        assert_eq!(registry.project_window(Path::new("/q")), None);
    }

    #[test]
    fn project_root_finds_the_root_of_a_window() {
        let mut registry = WindowRegistry::default();
        registry.add_project(id(2), PathBuf::from("/p"));
        assert_eq!(registry.project_root(id(2)), Some(Path::new("/p")));
        assert_eq!(registry.project_root(id(3)), None);
    }
}
