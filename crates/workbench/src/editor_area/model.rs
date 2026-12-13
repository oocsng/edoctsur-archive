//! The tab strip's state, without any UI: which tabs exist, which is active, which is a preview.
use std::path::PathBuf;

/// VS Code's text for a file that is binary or in an encoding we do not read.
pub const NOT_TEXT_MESSAGE: &str = "The file is not displayed in the text editor because it is either binary or uses an unsupported text encoding.";

/// VS Code's text for a file over the size limit.
pub fn too_large_message(bytes: u64) -> String {
    format!("The file is not displayed in the text editor because it is very large ({}).", format_size(bytes))
}

/// ByteSize.formatSize in Code-OSS: B without decimals, then KB, MB, GB, TB with two.
pub fn format_size(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["KB", "MB", "GB", "TB"];
    if bytes < 1024 {
        return format!("{bytes}B");
    }
    let mut size = bytes as f64 / 1024.0;
    let mut unit = 0;
    while size >= 1024.0 && unit < UNITS.len() - 1 {
        size /= 1024.0;
        unit += 1;
    }
    format!("{size:.2}{}", UNITS[unit])
}

#[derive(Clone, Debug, PartialEq)]
pub struct TabInfo {
    pub id: u64,
    pub path: Option<PathBuf>,
    pub title: String,
    pub preview: bool,
    pub dirty: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub enum CloseDecision {
    Closed,
    NeedsConfirmation { id: u64 },
}

/// What the user chose when asked about unsaved changes. A failed save counts as Cancel: nothing may close.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    Save,
    DontSave,
    Cancel,
}

/// Asks about each tab in turn. Stops at the first Cancel and returns false: the whole close is aborted.
pub async fn settle_all(ids: &[u64], mut ask: impl AsyncFnMut(u64) -> Answer) -> bool {
    for &id in ids {
        if ask(id).await == Answer::Cancel {
            return false;
        }
    }
    true
}

#[derive(Default)]
pub struct EditorGroupModel {
    tabs: Vec<TabInfo>,
    active: Option<u64>,
    /// Tab ids by recency of use, the most recent last.
    recent: Vec<u64>,
    next_id: u64,
    untitled: u32,
}

fn file_title(path: &std::path::Path) -> String {
    path.file_name().map_or_else(|| path.to_string_lossy().into_owned(), |n| n.to_string_lossy().into_owned())
}

impl EditorGroupModel {
    /// Opens a tab and makes it active. A path that is already open reuses its tab (and pins it unless `preview`);
    /// a new preview tab replaces the current preview tab; a new tab goes right of the active one.
    pub fn open(&mut self, path: Option<PathBuf>, preview: bool) -> u64 {
        if let Some(existing) = path.as_ref().and_then(|p| self.tabs.iter().find(|t| t.path.as_ref() == Some(p))).map(|t| t.id) {
            if !preview {
                self.pin(existing);
            }
            self.activate(existing);
            return existing;
        }
        let preview = preview && path.is_some();
        self.next_id += 1;
        let title = match &path {
            Some(p) => file_title(p),
            None => {
                self.untitled += 1;
                format!("Untitled-{}", self.untitled)
            }
        };
        let tab = TabInfo { id: self.next_id, path, title, preview, dirty: false };
        let old_preview = if preview { self.tabs.iter().position(|t| t.preview) } else { None };
        match old_preview {
            Some(i) => {
                let gone = std::mem::replace(&mut self.tabs[i], tab.clone()).id;
                self.recent.retain(|&r| r != gone);
            }
            None => {
                let at = self.active.and_then(|a| self.tabs.iter().position(|t| t.id == a)).map_or(self.tabs.len(), |i| i + 1);
                self.tabs.insert(at, tab.clone());
            }
        }
        self.activate(tab.id);
        tab.id
    }

    /// Opens a non-file tab (such as Settings) with a fixed title; never preview and does not number untitled tabs.
    pub fn open_custom(&mut self, title: String) -> u64 {
        self.open_custom_as(title, false)
    }

    /// As `open_custom`; a `preview` one takes the place of the current preview tab.
    pub fn open_custom_as(&mut self, title: String, preview: bool) -> u64 {
        self.next_id += 1;
        let tab = TabInfo { id: self.next_id, path: None, title, preview, dirty: false };
        let old_preview = if preview { self.tabs.iter().position(|t| t.preview) } else { None };
        match old_preview {
            Some(i) => {
                let gone = std::mem::replace(&mut self.tabs[i], tab.clone()).id;
                self.recent.retain(|&r| r != gone);
            }
            None => {
                let at = self.active.and_then(|a| self.tabs.iter().position(|t| t.id == a)).map_or(self.tabs.len(), |i| i + 1);
                self.tabs.insert(at, tab.clone());
            }
        }
        self.activate(tab.id);
        tab.id
    }

    pub fn activate(&mut self, id: u64) {
        if self.get(id).is_some() {
            self.recent.retain(|&r| r != id);
            self.recent.push(id);
            self.active = Some(id);
        }
    }

    pub fn pin(&mut self, id: u64) {
        if let Some(t) = self.tabs.iter_mut().find(|t| t.id == id) {
            t.preview = false;
        }
    }

    /// A dirty preview tab becomes pinned.
    pub fn set_dirty(&mut self, id: u64, dirty: bool) {
        if let Some(t) = self.tabs.iter_mut().find(|t| t.id == id) {
            t.dirty = dirty;
            if dirty {
                t.preview = false;
            }
        }
    }

    /// Save As gave an untitled tab (or any tab) a new file.
    pub fn set_path(&mut self, id: u64, path: PathBuf) {
        if let Some(t) = self.tabs.iter_mut().find(|t| t.id == id) {
            t.title = file_title(&path);
            t.path = Some(path);
        }
    }

    pub fn set_title(&mut self, id: u64, title: &str) {
        if let Some(t) = self.tabs.iter_mut().find(|t| t.id == id)
            && t.title != title
        {
            t.title = title.to_string();
        }
    }

    /// A dirty tab is left alone: the caller asks the user first.
    pub fn request_close(&mut self, id: u64) -> CloseDecision {
        if self.get(id).is_some_and(|t| t.dirty) {
            return CloseDecision::NeedsConfirmation { id };
        }
        self.force_close(id);
        CloseDecision::Closed
    }

    /// Closes without asking; the most recently used remaining tab becomes active.
    pub fn force_close(&mut self, id: u64) {
        self.tabs.retain(|t| t.id != id);
        self.recent.retain(|&r| r != id);
        if self.active == Some(id) {
            self.active = self.recent.last().copied();
        }
    }

    pub fn dirty_tabs(&self) -> Vec<u64> {
        self.tabs.iter().filter(|t| t.dirty).map(|t| t.id).collect()
    }

    pub fn tabs(&self) -> &[TabInfo] {
        &self.tabs
    }

    pub fn active(&self) -> Option<u64> {
        self.active
    }

    pub fn get(&self, id: u64) -> Option<&TabInfo> {
        self.tabs.iter().find(|t| t.id == id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(name: &str) -> Option<PathBuf> {
        Some(PathBuf::from(name))
    }

    fn titles(m: &EditorGroupModel) -> Vec<&str> {
        m.tabs().iter().map(|t| t.title.as_str()).collect()
    }

    #[test]
    fn preview_is_replaced_by_next_preview() {
        let mut m = EditorGroupModel::default();
        m.open(p("a.txt"), true);
        let b = m.open(p("b.txt"), true);
        assert_eq!(titles(&m), ["b.txt"]);
        assert_eq!(m.active(), Some(b));
        assert!(m.tabs()[0].preview);
    }

    #[test]
    fn double_open_pins() {
        let mut m = EditorGroupModel::default();
        let a = m.open(p("a.txt"), true);
        assert_eq!(m.open(p("a.txt"), false), a);
        assert_eq!(m.tabs().len(), 1);
        assert!(!m.tabs()[0].preview);
    }

    #[test]
    fn editing_preview_pins_it() {
        let mut m = EditorGroupModel::default();
        let a = m.open(p("a.txt"), true);
        m.set_dirty(a, true);
        assert!(!m.tabs()[0].preview);
        m.open(p("b.txt"), true);
        assert_eq!(titles(&m), ["a.txt", "b.txt"]);
    }

    #[test]
    fn closing_dirty_needs_confirmation() {
        let mut m = EditorGroupModel::default();
        let a = m.open(p("a.txt"), false);
        m.set_dirty(a, true);
        assert_eq!(m.request_close(a), CloseDecision::NeedsConfirmation { id: a });
        assert_eq!(m.tabs().len(), 1);
        assert_eq!(m.dirty_tabs(), [a]);
        m.set_dirty(a, false);
        assert_eq!(m.request_close(a), CloseDecision::Closed);
        assert!(m.tabs().is_empty() && m.active().is_none());
    }

    #[test]
    fn close_activates_previous() {
        let mut m = EditorGroupModel::default();
        let a = m.open(p("a.txt"), false);
        m.open(p("b.txt"), false);
        let c = m.open(p("c.txt"), false);
        m.activate(a);
        m.force_close(a);
        assert_eq!(m.active(), Some(c));
    }

    #[test]
    fn cancel_stops_the_close_and_skips_the_rest() {
        let mut asked = vec![];
        let ok = futures::executor::block_on(settle_all(&[1, 2, 3], async |id| {
            asked.push(id);
            if id == 2 { Answer::Cancel } else { Answer::DontSave }
        }));
        assert!(!ok);
        assert_eq!(asked, [1, 2]);
    }

    #[test]
    fn all_answered_means_the_close_goes_ahead() {
        let ok = futures::executor::block_on(settle_all(&[1, 2], async |id| if id == 1 { Answer::Save } else { Answer::DontSave }));
        assert!(ok);
        assert!(futures::executor::block_on(settle_all(&[], async |_| Answer::Cancel)));
    }

    #[test]
    fn sizes_are_formatted_like_vs_code() {
        assert_eq!(format_size(512), "512B");
        assert_eq!(format_size(1536), "1.50KB");
        assert_eq!(format_size(50 * 1024 * 1024 + 1024 * 1024 / 2), "50.50MB");
        assert_eq!(format_size(3 * 1024 * 1024 * 1024), "3.00GB");
        assert!(too_large_message(60 * 1024 * 1024).ends_with("very large (60.00MB)."));
    }

    #[test]
    fn untitled_tabs_are_numbered_and_never_preview() {
        let mut m = EditorGroupModel::default();
        m.open(None, true);
        m.open(None, true);
        assert_eq!(titles(&m), ["Untitled-1", "Untitled-2"]);
        assert!(m.tabs().iter().all(|t| !t.preview));
    }

    #[test]
    fn new_tab_opens_right_of_the_active_one() {
        let mut m = EditorGroupModel::default();
        let a = m.open(p("a.txt"), false);
        m.open(p("b.txt"), false);
        m.activate(a);
        m.open(p("c.txt"), false);
        assert_eq!(titles(&m), ["a.txt", "c.txt", "b.txt"]);
    }

    #[test]
    fn save_as_renames_the_tab() {
        let mut m = EditorGroupModel::default();
        let u = m.open(None, false);
        m.set_path(u, PathBuf::from("dir/new.txt"));
        assert_eq!(m.get(u).unwrap().title, "new.txt");
        assert_eq!(m.open(p("dir/new.txt"), true), u);
    }
}
