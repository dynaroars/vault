use std::collections::HashSet;
use std::env;
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use crate::deep_mtime::DeepMtimeEngine;
use crate::fs_ops::{
    Entry, SortDir, SortKey, copy_to_clipboard, copy_to_dir, delete_permanent, file_uri,
    format_mode, format_mtime_full, format_mtime_short, format_size, move_to_dir, open_external,
    read_directory, sort_entries, trash_path,
};
use crate::key::{Key, read_key_timeout};
use crate::term::Terminal;

const DOUBLE_CLICK_MS: u64 = 400;

struct Theme {
    header_bg: &'static str,
    header_fg: &'static str,
    active_path_bg: &'static str,
    active_path_fg: &'static str,
    inactive_path_bg: &'static str,
    inactive_path_fg: &'static str,
    col_hdr: &'static str,
    cursor_active: &'static str,
    cursor_inactive: &'static str,
    dir_fg: &'static str,
    link_fg: &'static str,
    mark_fg: &'static str,
    dim: &'static str,
    border: &'static str,
    bar_bg: &'static str,
    bar_key: &'static str,
    bar_fg: &'static str,
    status_err: &'static str,
    reset: &'static str,
}

impl Theme {
    fn for_bg(light_bg: bool) -> Self {
        if light_bg {
            Self {
                header_bg: "\x1b[48;5;252m",
                header_fg: "\x1b[38;5;235m",
                active_path_bg: "\x1b[48;5;33m",
                active_path_fg: "\x1b[97m",
                inactive_path_bg: "\x1b[48;5;254m",
                inactive_path_fg: "\x1b[38;5;240m",
                col_hdr: "\x1b[38;5;242m\x1b[4m",
                cursor_active: "\x1b[48;5;153m\x1b[38;5;16m",
                cursor_inactive: "\x1b[48;5;253m\x1b[38;5;236m",
                dir_fg: "\x1b[1;34m",
                link_fg: "\x1b[36m",
                mark_fg: "\x1b[1;33m",
                dim: "\x1b[38;5;244m",
                border: "\x1b[38;5;248m",
                bar_bg: "\x1b[48;5;253m",
                bar_key: "\x1b[1;38;5;25m",
                bar_fg: "\x1b[38;5;236m",
                status_err: "\x1b[1;31m",
                reset: "\x1b[0m",
            }
        } else {
            Self {
                header_bg: "\x1b[48;5;236m",
                header_fg: "\x1b[38;5;252m",
                active_path_bg: "\x1b[48;5;25m",
                active_path_fg: "\x1b[97m",
                inactive_path_bg: "\x1b[48;5;238m",
                inactive_path_fg: "\x1b[38;5;248m",
                col_hdr: "\x1b[38;5;245m\x1b[4m",
                cursor_active: "\x1b[48;5;24m\x1b[97m",
                cursor_inactive: "\x1b[48;5;237m\x1b[38;5;250m",
                dir_fg: "\x1b[1;38;5;75m",
                link_fg: "\x1b[38;5;80m",
                mark_fg: "\x1b[1;38;5;220m",
                dim: "\x1b[38;5;244m",
                border: "\x1b[38;5;240m",
                bar_bg: "\x1b[48;5;235m",
                bar_key: "\x1b[1;38;5;117m",
                bar_fg: "\x1b[38;5;250m",
                status_err: "\x1b[1;38;5;203m",
                reset: "\x1b[0m",
            }
        }
    }
}

struct Pane {
    dir: PathBuf,
    all_entries: Vec<Entry>,
    visible: Vec<usize>, // indices into all_entries
    cursor: usize,
    scroll: usize,
    marks: HashSet<PathBuf>,
    filter: String,
    sort_key: SortKey,
    sort_dir: SortDir,
    error: Option<String>,
}

impl Pane {
    fn new(dir: PathBuf) -> Self {
        Self {
            dir,
            all_entries: Vec::new(),
            visible: Vec::new(),
            cursor: 0,
            scroll: 0,
            marks: HashSet::new(),
            filter: String::new(),
            sort_key: SortKey::Modified,
            sort_dir: SortDir::Desc,
            error: None,
        }
    }

    fn reload(
        &mut self,
        show_hidden: bool,
        use_deep: bool,
        skip_build_cache: bool,
        dirs_first: bool,
        engine: &mut DeepMtimeEngine,
        select_path: Option<&Path>,
    ) {
        self.error = None;
        match read_directory(&self.dir, show_hidden) {
            Ok(mut entries) => {
                for e in &mut entries {
                    if use_deep && e.is_dir && !e.is_symlink {
                        if let Some(m) = engine.get_cached(&e.path, skip_build_cache) {
                            e.deep_mtime = Some(m);
                            e.scanning = false;
                        } else {
                            e.scanning = true;
                            engine.request(e.path.clone(), skip_build_cache);
                        }
                    }
                }
                self.all_entries = entries;
                self.marks
                    .retain(|p| self.all_entries.iter().any(|e| &e.path == p));
                self.resort(use_deep, dirs_first, select_path);
            }
            Err(e) => {
                self.all_entries.clear();
                self.visible.clear();
                self.cursor = 0;
                self.scroll = 0;
                self.error = Some(e.to_string());
            }
        }
    }

    fn resort(&mut self, use_deep: bool, dirs_first: bool, select_path: Option<&Path>) {
        let keep_path = select_path.map(|p| p.to_path_buf()).or_else(|| {
            if self.cursor > 0 {
                self.selected().map(|e| e.path.clone())
            } else {
                None
            }
        });

        sort_entries(
            &mut self.all_entries,
            self.sort_key,
            self.sort_dir,
            use_deep,
            dirs_first,
        );
        self.rebuild_visible();

        if let Some(target) = keep_path {
            if let Some(pos) = self
                .visible
                .iter()
                .position(|&idx| self.all_entries[idx].path == target)
            {
                self.cursor = pos;
                return;
            }
        }
        if self.visible.is_empty() {
            self.cursor = 0;
        } else if self.cursor >= self.visible.len() {
            self.cursor = self.visible.len() - 1;
        }
    }

    fn rebuild_visible(&mut self) {
        let needle = self.filter.to_lowercase();
        self.visible.clear();
        for (i, e) in self.all_entries.iter().enumerate() {
            if needle.is_empty() || e.name.to_lowercase().contains(&needle) {
                self.visible.push(i);
            }
        }
        if self.visible.is_empty() {
            self.cursor = 0;
            self.scroll = 0;
        } else if self.cursor >= self.visible.len() {
            self.cursor = self.visible.len() - 1;
        }
    }

    fn selected(&self) -> Option<&Entry> {
        self.visible
            .get(self.cursor)
            .and_then(|&idx| self.all_entries.get(idx))
    }

    fn target_paths(&self) -> Vec<PathBuf> {
        if !self.marks.is_empty() {
            self.visible
                .iter()
                .filter_map(|&idx| {
                    let p = &self.all_entries[idx].path;
                    if self.marks.contains(p) {
                        Some(p.clone())
                    } else {
                        None
                    }
                })
                .collect()
        } else if let Some(e) = self.selected() {
            vec![e.path.clone()]
        } else {
            Vec::new()
        }
    }

    fn ensure_visible(&mut self, list_height: usize) {
        if list_height == 0 {
            return;
        }
        if self.cursor < self.scroll {
            self.scroll = self.cursor;
        } else if self.cursor >= self.scroll + list_height {
            self.scroll = self.cursor + 1 - list_height;
        }
    }

    fn move_cursor(&mut self, delta: isize, list_height: usize) {
        if self.visible.is_empty() {
            self.cursor = 0;
            self.scroll = 0;
            return;
        }
        let max = self.visible.len() - 1;
        let next = if delta < 0 {
            self.cursor.saturating_sub(delta.unsigned_abs())
        } else {
            (self.cursor + delta as usize).min(max)
        };
        self.cursor = next;
        self.ensure_visible(list_height);
    }

    fn scroll_view(&mut self, delta: isize, list_height: usize) {
        if self.visible.is_empty() {
            return;
        }
        let max_scroll = self.visible.len().saturating_sub(list_height);
        if delta < 0 {
            self.scroll = self.scroll.saturating_sub(delta.unsigned_abs());
        } else {
            self.scroll = (self.scroll + delta as usize).min(max_scroll);
        }
        if self.cursor < self.scroll {
            self.cursor = self.scroll;
        } else if list_height > 0 && self.cursor >= self.scroll + list_height {
            self.cursor = (self.scroll + list_height - 1).min(self.visible.len() - 1);
        }
    }
}

#[derive(Clone, Copy)]
enum BarAction {
    Copy,
    Move,
    Rename,
    Mkdir,
    Trash,
    Edit,
    ToggleDeep,
    ToggleSkipCache,
    ToggleHidden,
    Help,
    Quit,
}

enum Prompt {
    Filter,
    Rename { orig: PathBuf, input: String },
    Mkdir { input: String },
    NewFile { input: String },
    Goto { input: String },
    ConfirmTrash { paths: Vec<PathBuf> },
    ConfirmDelete { paths: Vec<PathBuf> },
    ConfirmCopy { paths: Vec<PathBuf>, dst: PathBuf },
    ConfirmMove { paths: Vec<PathBuf>, dst: PathBuf },
}

#[derive(Default)]
struct HitMap {
    breadcrumbs: [Vec<(usize, usize, PathBuf)>; 2],
    headers: [Vec<(usize, usize, SortKey)>; 2],
    bar_buttons: Vec<(usize, usize, BarAction)>,
    split_col: usize,
    list_top: usize,
    list_height: usize,
}

struct App {
    panes: [Pane; 2],
    active: usize,
    show_hidden: bool,
    use_deep: bool,
    skip_build_cache: bool,
    dirs_first: bool,
    engine: DeepMtimeEngine,
    prompt: Option<Prompt>,
    show_help: bool,
    cx_prefix: bool,
    status: Option<(String, bool)>,
    last_click: Option<(usize, usize, Instant)>,
    hitmap: HitMap,
    quit: bool,
}

impl App {
    fn new(left: PathBuf, right: PathBuf) -> Self {
        let mut app = Self {
            panes: [Pane::new(left), Pane::new(right)],
            active: 0,
            show_hidden: false,
            use_deep: true,
            skip_build_cache: true,
            dirs_first: true,
            engine: DeepMtimeEngine::new(),
            prompt: None,
            show_help: false,
            cx_prefix: false,
            status: None,
            last_click: None,
            hitmap: HitMap::default(),
            quit: false,
        };
        app.reload_pane(0, None);
        app.reload_pane(1, None);
        app
    }

    fn set_status(&mut self, msg: impl Into<String>, is_err: bool) {
        self.status = Some((msg.into(), is_err));
    }

    fn reload_pane(&mut self, idx: usize, select_path: Option<&Path>) {
        self.panes[idx].reload(
            self.show_hidden,
            self.use_deep,
            self.skip_build_cache,
            self.dirs_first,
            &mut self.engine,
            select_path,
        );
    }

    fn reload_both(&mut self) {
        let sel0 = self.panes[0].selected().map(|e| e.path.clone());
        let sel1 = self.panes[1].selected().map(|e| e.path.clone());
        self.reload_pane(0, sel0.as_deref());
        self.reload_pane(1, sel1.as_deref());
    }

    fn poll_deep_results(&mut self) -> bool {
        let results = self.engine.drain_results();
        if results.is_empty() {
            return false;
        }
        let mut changed = false;
        for pane in &mut self.panes {
            let mut pane_dirty = false;
            for res in &results {
                if res.skip_build_cache != self.skip_build_cache {
                    continue;
                }
                for entry in &mut pane.all_entries {
                    if entry.path == res.dir {
                        entry.deep_mtime = res.mtime;
                        entry.scanning = false;
                        pane_dirty = true;
                    }
                }
            }
            if pane_dirty {
                let selected = pane.selected().map(|e| e.path.clone());
                pane.resort(self.use_deep, self.dirs_first, selected.as_deref());
                changed = true;
            }
        }
        changed
    }

    fn navigate_pane(&mut self, idx: usize, new_dir: PathBuf, select_child: Option<&Path>) {
        self.panes[idx].dir = new_dir;
        self.panes[idx].filter.clear();
        self.panes[idx].marks.clear();
        self.panes[idx].cursor = 0;
        self.panes[idx].scroll = 0;
        self.reload_pane(idx, select_child);
        let h = self.hitmap.list_height;
        self.panes[idx].ensure_visible(h);
    }

    fn go_parent(&mut self, idx: usize) {
        let cur = self.panes[idx].dir.clone();
        if let Some(parent) = cur.parent() {
            let parent = parent.to_path_buf();
            if parent != cur {
                self.navigate_pane(idx, parent, Some(&cur));
            }
        }
    }

    fn open_selected(&mut self, idx: usize) {
        let Some(entry) = self.panes[idx].selected().cloned() else {
            return;
        };
        if entry.is_dir {
            let target = entry.path.canonicalize().unwrap_or(entry.path);
            self.navigate_pane(idx, target, None);
        } else {
            match open_external(&entry.path) {
                Ok(()) => self.set_status(format!("Opened {}", entry.name), false),
                Err(e) => self.set_status(format!("xdg-open failed: {e}"), true),
            }
        }
    }

    fn edit_selected(&mut self, term: &Terminal) {
        let Some(entry) = self.panes[self.active].selected().cloned() else {
            return;
        };
        if entry.is_dir {
            self.set_status("Cannot edit a directory", true);
            return;
        }
        let configured = env::var("EDITOR").ok().filter(|s| !s.is_empty());
        let mut editor = configured.as_deref().unwrap_or("vmacs");
        term.suspend();
        let mut status = Command::new(editor).arg(&entry.path).status();
        if configured.is_none() && matches!(&status, Err(e) if e.kind() == io::ErrorKind::NotFound)
        {
            editor = "vi";
            status = Command::new(editor).arg(&entry.path).status();
        }
        term.resume();
        match status {
            Ok(exit) if !exit.success() => self.set_status(format!("{editor}: {exit}"), true),
            Ok(_) => {
                if let Some(parent) = entry.path.parent() {
                    self.engine.invalidate_under(parent);
                }
                self.reload_both();
                self.set_status(format!("Edited {}", entry.name), false);
            }
            Err(e) => self.set_status(format!("Failed to launch {editor}: {e}"), true),
        }
    }

    fn start_action(&mut self, action: BarAction, term: &Terminal) {
        let other = 1 - self.active;
        match action {
            BarAction::Copy => {
                let paths = self.panes[self.active].target_paths();
                if paths.is_empty() {
                    self.set_status("Nothing selected", true);
                    return;
                }
                let dst = self.panes[other].dir.clone();
                self.prompt = Some(Prompt::ConfirmCopy { paths, dst });
            }
            BarAction::Move => {
                let paths = self.panes[self.active].target_paths();
                if paths.is_empty() {
                    self.set_status("Nothing selected", true);
                    return;
                }
                let dst = self.panes[other].dir.clone();
                self.prompt = Some(Prompt::ConfirmMove { paths, dst });
            }
            BarAction::Rename => {
                if let Some(e) = self.panes[self.active].selected().cloned() {
                    self.prompt = Some(Prompt::Rename {
                        orig: e.path,
                        input: e.name,
                    });
                }
            }
            BarAction::Mkdir => {
                self.prompt = Some(Prompt::Mkdir {
                    input: String::new(),
                });
            }
            BarAction::Trash => {
                let paths = self.panes[self.active].target_paths();
                if paths.is_empty() {
                    self.set_status("Nothing selected", true);
                    return;
                }
                self.prompt = Some(Prompt::ConfirmTrash { paths });
            }
            BarAction::Edit => self.edit_selected(term),
            BarAction::ToggleDeep => {
                self.use_deep = !self.use_deep;
                self.reload_both();
                self.set_status(
                    if self.use_deep {
                        "Deep folder mtime: ON"
                    } else {
                        "Deep folder mtime: OFF (shallow)"
                    },
                    false,
                );
            }
            BarAction::ToggleSkipCache => {
                self.skip_build_cache = !self.skip_build_cache;
                self.reload_both();
                self.set_status(
                    if self.skip_build_cache {
                        "Deep mtime: skipping build/cache dirs"
                    } else {
                        "Deep mtime: scanning all dirs"
                    },
                    false,
                );
            }
            BarAction::ToggleHidden => {
                self.show_hidden = !self.show_hidden;
                self.reload_both();
                self.set_status(
                    if self.show_hidden {
                        "Hidden files: shown"
                    } else {
                        "Hidden files: hidden"
                    },
                    false,
                );
            }
            BarAction::Help => self.show_help = !self.show_help,
            BarAction::Quit => self.quit = true,
        }
    }

    fn handle_key(&mut self, key: Key, term: &Terminal) {
        if self.show_help {
            match key {
                Key::Timeout | Key::Resize | Key::MouseIgnore => {}
                _ => self.show_help = false,
            }
            return;
        }

        if self.prompt.is_some() {
            self.handle_prompt_key(key);
            return;
        }

        if self.cx_prefix {
            self.cx_prefix = false;
            match key {
                Key::Char('o') | Key::Ctrl(b'o') => self.active = 1 - self.active,
                Key::Ctrl(b'c') => self.quit = true,
                Key::Ctrl(b'f') => {
                    let cur = self.panes[self.active].dir.to_string_lossy().into_owned();
                    self.prompt = Some(Prompt::Goto { input: cur });
                }
                Key::Ctrl(b'g') | Key::Esc => self.set_status("Cancelled", false),
                _ => {}
            }
            return;
        }

        let list_h = self.hitmap.list_height.max(1);
        match key {
            Key::Timeout | Key::Resize | Key::MouseIgnore => {}
            Key::Ctrl(b'x') => {
                self.cx_prefix = true;
                self.set_status("C-x ...", false);
            }
            Key::Ctrl(b'g') | Key::Esc => {
                let p = &mut self.panes[self.active];
                if !p.filter.is_empty() {
                    p.filter.clear();
                    p.rebuild_visible();
                    self.set_status("Filter cleared", false);
                } else if !p.marks.is_empty() {
                    p.marks.clear();
                    self.set_status("Marks cleared", false);
                } else {
                    self.status = None;
                }
            }
            Key::Char('q') => self.quit = true,
            Key::Tab | Key::BackTab => self.active = 1 - self.active,
            Key::Up | Key::Ctrl(b'p') => self.panes[self.active].move_cursor(-1, list_h),
            Key::Down | Key::Ctrl(b'n') => self.panes[self.active].move_cursor(1, list_h),
            Key::PageUp | Key::Meta('v') => {
                self.panes[self.active].move_cursor(-(list_h as isize), list_h)
            }
            Key::PageDown | Key::Ctrl(b'v') => {
                self.panes[self.active].move_cursor(list_h as isize, list_h)
            }
            Key::Home | Key::Meta('<') | Key::Ctrl(b'a') => {
                let p = &mut self.panes[self.active];
                p.cursor = 0;
                p.ensure_visible(list_h);
            }
            Key::End | Key::Meta('>') | Key::Ctrl(b'e') => {
                let p = &mut self.panes[self.active];
                if !p.visible.is_empty() {
                    p.cursor = p.visible.len() - 1;
                    p.ensure_visible(list_h);
                }
            }
            Key::Enter | Key::Right | Key::Ctrl(b'f') => self.open_selected(self.active),
            Key::Backspace | Key::Left | Key::Ctrl(b'b') => self.go_parent(self.active),
            Key::Char(' ') | Key::Ctrl(b' ') => {
                let p = &mut self.panes[self.active];
                if let Some(path) = p.selected().map(|e| e.path.clone()) {
                    if !p.marks.remove(&path) {
                        p.marks.insert(path);
                    }
                    p.move_cursor(1, list_h);
                }
            }
            Key::Meta('a') => {
                let p = &mut self.panes[self.active];
                if p.marks.len() == p.visible.len() && !p.visible.is_empty() {
                    p.marks.clear();
                } else {
                    for &idx in &p.visible {
                        p.marks.insert(p.all_entries[idx].path.clone());
                    }
                }
            }
            Key::Char('=') => {
                let dir = self.panes[self.active].dir.clone();
                let other = 1 - self.active;
                self.navigate_pane(other, dir, None);
                self.set_status("Synced other pane", false);
            }
            Key::Char('S') | Key::Meta('s') => {
                self.panes.swap(0, 1);
                self.active = 1 - self.active;
            }
            Key::Char('c') | Key::F(5) => self.start_action(BarAction::Copy, term),
            Key::Char('m') | Key::F(6) => self.start_action(BarAction::Move, term),
            Key::Char('r') | Key::F(2) => self.start_action(BarAction::Rename, term),
            Key::Char('+') | Key::F(7) => self.start_action(BarAction::Mkdir, term),
            Key::Char('n') => {
                self.prompt = Some(Prompt::NewFile {
                    input: String::new(),
                });
            }
            Key::Char('d') | Key::Delete | Key::F(8) => self.start_action(BarAction::Trash, term),
            Key::Char('D') => {
                let paths = self.panes[self.active].target_paths();
                if !paths.is_empty() {
                    self.prompt = Some(Prompt::ConfirmDelete { paths });
                }
            }
            Key::Char('e') => self.start_action(BarAction::Edit, term),
            Key::Char('o') => {
                if let Some(e) = self.panes[self.active].selected().cloned() {
                    match open_external(&e.path) {
                        Ok(()) => self.set_status(format!("Opened {}", e.name), false),
                        Err(err) => self.set_status(format!("xdg-open failed: {err}"), true),
                    }
                }
            }
            Key::Char('w') | Key::Meta('w') => {
                let paths = self.panes[self.active].target_paths();
                if !paths.is_empty() {
                    let text = paths
                        .iter()
                        .map(|p| p.to_string_lossy().into_owned())
                        .collect::<Vec<_>>()
                        .join("\n");
                    match copy_to_clipboard(&text, None) {
                        Ok(()) => self.set_status("Copied path to clipboard", false),
                        Err(e) => self.set_status(e.to_string(), true),
                    }
                }
            }
            Key::Char('W') => {
                let paths = self.panes[self.active].target_paths();
                if !paths.is_empty() {
                    let text = paths
                        .iter()
                        .map(|p| file_uri(p))
                        .collect::<Vec<_>>()
                        .join("\r\n");
                    match copy_to_clipboard(&text, Some("text/uri-list")) {
                        Ok(()) => self.set_status("Copied file URI(s) to clipboard", false),
                        Err(e) => self.set_status(e.to_string(), true),
                    }
                }
            }
            Key::Char('s') => {
                let p = &mut self.panes[self.active];
                p.sort_key = p.sort_key.next();
                p.sort_dir = match p.sort_key {
                    SortKey::Name => SortDir::Asc,
                    SortKey::Modified | SortKey::Size => SortDir::Desc,
                };
                let label = format!("Sort: {} {}", p.sort_key.label(), p.sort_dir.arrow());
                p.resort(self.use_deep, self.dirs_first, None);
                self.set_status(label, false);
            }
            Key::Char('R') => {
                let p = &mut self.panes[self.active];
                p.sort_dir = p.sort_dir.toggle();
                let label = format!("Sort: {} {}", p.sort_key.label(), p.sort_dir.arrow());
                p.resort(self.use_deep, self.dirs_first, None);
                self.set_status(label, false);
            }
            Key::Char('t') => self.start_action(BarAction::ToggleDeep, term),
            Key::Char('b') => self.start_action(BarAction::ToggleSkipCache, term),
            Key::Char('g') => {
                self.dirs_first = !self.dirs_first;
                self.panes[0].resort(self.use_deep, self.dirs_first, None);
                self.panes[1].resort(self.use_deep, self.dirs_first, None);
                self.set_status(
                    if self.dirs_first {
                        "Folders first: ON"
                    } else {
                        "Folders first: OFF (mixed)"
                    },
                    false,
                );
            }
            Key::Char('.') | Key::Ctrl(b'h') => self.start_action(BarAction::ToggleHidden, term),
            Key::Char('/') | Key::Ctrl(b's') => {
                self.prompt = Some(Prompt::Filter);
            }
            Key::Char('~') => {
                if let Ok(home) = env::var("HOME") {
                    self.navigate_pane(self.active, PathBuf::from(home), None);
                }
            }
            Key::Char('G') => {
                let cur = self.panes[self.active].dir.to_string_lossy().into_owned();
                self.prompt = Some(Prompt::Goto { input: cur });
            }
            Key::Char('u') | Key::Ctrl(b'l') => {
                self.engine.clear_cache();
                self.reload_both();
                self.set_status("Refreshed", false);
            }
            Key::Char('?') | Key::F(1) => self.show_help = true,
            Key::MouseClick {
                row,
                col,
                shift,
                ctrl,
            } => self.handle_mouse_click(row, col, shift, ctrl, term),
            Key::ScrollUp(_row, col) => {
                let idx = if col < self.hitmap.split_col { 0 } else { 1 };
                self.panes[idx].scroll_view(-3, list_h);
            }
            Key::ScrollDown(_row, col) => {
                let idx = if col < self.hitmap.split_col { 0 } else { 1 };
                self.panes[idx].scroll_view(3, list_h);
            }
            _ => {}
        }
    }

    fn handle_mouse_click(
        &mut self,
        row: usize,
        col: usize,
        shift: bool,
        ctrl: bool,
        term: &Terminal,
    ) {
        let (rows, _cols) = term.size();
        // Bottom action bar
        if row + 1 == rows {
            for &(c0, c1, act) in &self.hitmap.bar_buttons {
                if col >= c0 && col < c1 {
                    self.start_action(act, term);
                    return;
                }
            }
            return;
        }

        let pane_idx = if col < self.hitmap.split_col {
            0
        } else if col > self.hitmap.split_col {
            1
        } else {
            return;
        };

        // Breadcrumb row (row 1)
        if row == 1 {
            self.active = pane_idx;
            let hit = self.hitmap.breadcrumbs[pane_idx]
                .iter()
                .find(|(c0, c1, _)| col >= *c0 && col < *c1)
                .map(|(_, _, p)| p.clone());
            if let Some(target) = hit {
                self.navigate_pane(pane_idx, target, None);
            }
            return;
        }

        // Column headers row (row 2)
        if row == 2 {
            self.active = pane_idx;
            let hit = self.hitmap.headers[pane_idx]
                .iter()
                .find(|(c0, c1, _)| col >= *c0 && col < *c1)
                .map(|(_, _, k)| *k);
            if let Some(sort_key) = hit {
                let p = &mut self.panes[pane_idx];
                if p.sort_key == sort_key {
                    p.sort_dir = p.sort_dir.toggle();
                } else {
                    p.sort_key = sort_key;
                    p.sort_dir = match sort_key {
                        SortKey::Name => SortDir::Asc,
                        SortKey::Modified | SortKey::Size => SortDir::Desc,
                    };
                }
                p.resort(self.use_deep, self.dirs_first, None);
            }
            return;
        }

        // File list rows
        if row >= self.hitmap.list_top && row < self.hitmap.list_top + self.hitmap.list_height {
            self.active = pane_idx;
            let rel = row - self.hitmap.list_top;
            let entry_idx = self.panes[pane_idx].scroll + rel;
            if entry_idx >= self.panes[pane_idx].visible.len() {
                return;
            }
            let prev_cursor = self.panes[pane_idx].cursor;
            self.panes[pane_idx].cursor = entry_idx;

            if shift {
                let lo = prev_cursor.min(entry_idx);
                let hi = prev_cursor.max(entry_idx);
                let p = &mut self.panes[pane_idx];
                for i in lo..=hi {
                    let path = p.all_entries[p.visible[i]].path.clone();
                    p.marks.insert(path);
                }
                self.last_click = None;
                return;
            }
            if ctrl {
                let p = &mut self.panes[pane_idx];
                let path = p.all_entries[p.visible[entry_idx]].path.clone();
                if !p.marks.remove(&path) {
                    p.marks.insert(path);
                }
                self.last_click = None;
                return;
            }

            let now = Instant::now();
            let is_double = self
                .last_click
                .is_some_and(|(lp, li, t)| {
                    lp == pane_idx
                        && li == entry_idx
                        && now.duration_since(t) <= Duration::from_millis(DOUBLE_CLICK_MS)
                });
            if is_double {
                self.last_click = None;
                self.open_selected(pane_idx);
            } else {
                self.last_click = Some((pane_idx, entry_idx, now));
            }
        }
    }

    fn handle_prompt_key(&mut self, key: Key) {
        if matches!(key, Key::Timeout | Key::Resize | Key::MouseIgnore) {
            return;
        }
        let Some(mut prompt) = self.prompt.take() else {
            return;
        };

        match &mut prompt {
            Prompt::Filter => match key {
                Key::Esc | Key::Ctrl(b'g') => {
                    let p = &mut self.panes[self.active];
                    p.filter.clear();
                    p.rebuild_visible();
                }
                Key::Enter => {
                    // Keep filter active and close prompt
                }
                Key::Backspace => {
                    let p = &mut self.panes[self.active];
                    p.filter.pop();
                    p.rebuild_visible();
                    self.prompt = Some(prompt);
                }
                Key::Char(c) => {
                    let p = &mut self.panes[self.active];
                    p.filter.push(c);
                    p.rebuild_visible();
                    self.prompt = Some(prompt);
                }
                Key::Paste(s) => {
                    let p = &mut self.panes[self.active];
                    p.filter.push_str(s.trim_end_matches('\n'));
                    p.rebuild_visible();
                    self.prompt = Some(prompt);
                }
                _ => {
                    self.prompt = Some(prompt);
                }
            },
            Prompt::Rename { orig, input } => match key {
                Key::Esc | Key::Ctrl(b'g') => self.set_status("Rename cancelled", false),
                Key::Enter => {
                    let name = input.trim();
                    if !name.is_empty() && !name.contains('/') {
                        if let Some(parent) = orig.parent() {
                            let new_path = parent.join(name);
                            match crate::fs_ops::rename_new(orig, &new_path) {
                                Ok(()) => {
                                    self.engine.invalidate_under(parent);
                                    self.reload_both();
                                    self.set_status(format!("Renamed to {name}"), false);
                                }
                                Err(e) => self.set_status(format!("Rename failed: {e}"), true),
                            }
                        }
                    } else {
                        self.set_status("Invalid filename", true);
                    }
                }
                Key::Backspace => {
                    input.pop();
                    self.prompt = Some(prompt);
                }
                Key::Ctrl(b'u') => {
                    input.clear();
                    self.prompt = Some(prompt);
                }
                Key::Char(c) => {
                    input.push(c);
                    self.prompt = Some(prompt);
                }
                Key::Paste(s) => {
                    input.push_str(s.trim_end_matches('\n'));
                    self.prompt = Some(prompt);
                }
                _ => self.prompt = Some(prompt),
            },
            Prompt::Mkdir { input } => match key {
                Key::Esc | Key::Ctrl(b'g') => self.set_status("Mkdir cancelled", false),
                Key::Enter => {
                    let name = input.trim();
                    if !name.is_empty() {
                        let target = self.panes[self.active].dir.join(name);
                        match fs::create_dir_all(&target) {
                            Ok(()) => {
                                let dir = self.panes[self.active].dir.clone();
                                self.engine.invalidate_under(&dir);
                                self.reload_both();
                                self.set_status(format!("Created {name}/"), false);
                            }
                            Err(e) => self.set_status(format!("Mkdir failed: {e}"), true),
                        }
                    }
                }
                Key::Backspace => {
                    input.pop();
                    self.prompt = Some(prompt);
                }
                Key::Ctrl(b'u') => {
                    input.clear();
                    self.prompt = Some(prompt);
                }
                Key::Char(c) => {
                    input.push(c);
                    self.prompt = Some(prompt);
                }
                Key::Paste(s) => {
                    input.push_str(s.trim_end_matches('\n'));
                    self.prompt = Some(prompt);
                }
                _ => self.prompt = Some(prompt),
            },
            Prompt::NewFile { input } => match key {
                Key::Esc | Key::Ctrl(b'g') => self.set_status("Cancelled", false),
                Key::Enter => {
                    let name = input.trim();
                    if !name.is_empty() && !name.contains('/') {
                        let target = self.panes[self.active].dir.join(name);
                        match fs::OpenOptions::new()
                            .create_new(true)
                            .write(true)
                            .open(&target)
                        {
                            Ok(_) => {
                                let dir = self.panes[self.active].dir.clone();
                                self.engine.invalidate_under(&dir);
                                self.reload_both();
                                self.set_status(format!("Created {name}"), false);
                            }
                            Err(e) => self.set_status(format!("Create failed: {e}"), true),
                        }
                    } else {
                        self.set_status("Invalid filename", true);
                    }
                }
                Key::Backspace => {
                    input.pop();
                    self.prompt = Some(prompt);
                }
                Key::Ctrl(b'u') => {
                    input.clear();
                    self.prompt = Some(prompt);
                }
                Key::Char(c) => {
                    input.push(c);
                    self.prompt = Some(prompt);
                }
                Key::Paste(s) => {
                    input.push_str(s.trim_end_matches('\n'));
                    self.prompt = Some(prompt);
                }
                _ => self.prompt = Some(prompt),
            },
            Prompt::Goto { input } => match key {
                Key::Esc | Key::Ctrl(b'g') => self.set_status("Cancelled", false),
                Key::Enter => {
                    let raw = input.trim();
                    let expanded = if let Some(rest) = raw.strip_prefix("~/") {
                        env::var("HOME")
                            .map(|h| PathBuf::from(h).join(rest))
                            .unwrap_or_else(|_| PathBuf::from(raw))
                    } else if raw == "~" {
                        env::var("HOME")
                            .map(PathBuf::from)
                            .unwrap_or_else(|_| PathBuf::from(raw))
                    } else {
                        PathBuf::from(raw)
                    };
                    if expanded.is_dir() {
                        let canon = expanded.canonicalize().unwrap_or(expanded);
                        self.navigate_pane(self.active, canon, None);
                    } else {
                        self.set_status(format!("Not a directory: {raw}"), true);
                    }
                }
                Key::Backspace => {
                    input.pop();
                    self.prompt = Some(prompt);
                }
                Key::Ctrl(b'u') => {
                    input.clear();
                    self.prompt = Some(prompt);
                }
                Key::Char(c) => {
                    input.push(c);
                    self.prompt = Some(prompt);
                }
                Key::Paste(s) => {
                    input.push_str(s.trim_end_matches('\n'));
                    self.prompt = Some(prompt);
                }
                _ => self.prompt = Some(prompt),
            },
            Prompt::ConfirmTrash { paths } => match key {
                Key::Char('y') | Key::Char('Y') | Key::Enter => {
                    let mut ok = 0usize;
                    let mut last_err = None;
                    for p in paths.iter() {
                        match trash_path(p) {
                            Ok(_) => ok += 1,
                            Err(e) => last_err = Some(e.to_string()),
                        }
                    }
                    let dir = self.panes[self.active].dir.clone();
                    self.engine.invalidate_under(&dir);
                    self.panes[self.active].marks.clear();
                    self.reload_both();
                    if let Some(err) = last_err {
                        self.set_status(format!("Trashed {ok}, error: {err}"), true);
                    } else {
                        self.set_status(format!("Moved {ok} item(s) to Trash"), false);
                    }
                }
                _ => self.set_status("Trash cancelled", false),
            },
            Prompt::ConfirmDelete { paths } => match key {
                Key::Char('y') | Key::Char('Y') => {
                    let mut ok = 0usize;
                    let mut last_err = None;
                    for p in paths.iter() {
                        match delete_permanent(p) {
                            Ok(()) => ok += 1,
                            Err(e) => last_err = Some(e.to_string()),
                        }
                    }
                    let dir = self.panes[self.active].dir.clone();
                    self.engine.invalidate_under(&dir);
                    self.panes[self.active].marks.clear();
                    self.reload_both();
                    if let Some(err) = last_err {
                        self.set_status(format!("Deleted {ok}, error: {err}"), true);
                    } else {
                        self.set_status(format!("Permanently deleted {ok} item(s)"), false);
                    }
                }
                _ => self.set_status("Delete cancelled", false),
            },
            Prompt::ConfirmCopy { paths, dst } => match key {
                Key::Char('y') | Key::Char('Y') | Key::Enter => {
                    let mut ok = 0usize;
                    let mut last_err = None;
                    for p in paths.iter() {
                        match copy_to_dir(p, dst) {
                            Ok(_) => ok += 1,
                            Err(e) => last_err = Some(e.to_string()),
                        }
                    }
                    self.engine.invalidate_under(dst);
                    self.panes[self.active].marks.clear();
                    self.reload_both();
                    if let Some(err) = last_err {
                        self.set_status(format!("Copied {ok}, error: {err}"), true);
                    } else {
                        self.set_status(format!("Copied {ok} item(s)"), false);
                    }
                }
                _ => self.set_status("Copy cancelled", false),
            },
            Prompt::ConfirmMove { paths, dst } => match key {
                Key::Char('y') | Key::Char('Y') | Key::Enter => {
                    let mut ok = 0usize;
                    let mut last_err = None;
                    for p in paths.iter() {
                        match move_to_dir(p, dst) {
                            Ok(_) => ok += 1,
                            Err(e) => last_err = Some(e.to_string()),
                        }
                    }
                    let src_dir = self.panes[self.active].dir.clone();
                    self.engine.invalidate_under(&src_dir);
                    self.engine.invalidate_under(dst);
                    self.panes[self.active].marks.clear();
                    self.reload_both();
                    if let Some(err) = last_err {
                        self.set_status(format!("Moved {ok}, error: {err}"), true);
                    } else {
                        self.set_status(format!("Moved {ok} item(s)"), false);
                    }
                }
                _ => self.set_status("Move cancelled", false),
            },
        }
    }

    fn render(&mut self, term: &Terminal) {
        let (rows, cols) = term.size();
        let theme = Theme::for_bg(term.light_bg);
        let split_col = cols / 2;
        let left_w = split_col;
        let right_w = cols.saturating_sub(split_col + 1);
        let list_top = 3;
        let list_height = rows.saturating_sub(5); // rows 0,1,2 top + 2 bottom rows

        self.hitmap = HitMap {
            breadcrumbs: [Vec::new(), Vec::new()],
            headers: [Vec::new(), Vec::new()],
            bar_buttons: Vec::new(),
            split_col,
            list_top,
            list_height,
        };

        self.panes[0].ensure_visible(list_height);
        self.panes[1].ensure_visible(list_height);

        let mut out = String::with_capacity(rows * cols * 2);
        out.push_str("\x1b[?25l\x1b[H");

        // Row 0: Top title bar
        let scanning = if self.engine.has_pending() {
            " [scanning...]"
        } else {
            ""
        };
        let mode_str = if self.use_deep {
            if self.skip_build_cache {
                "Deep mtime (skip build/cache)"
            } else {
                "Deep mtime (all dirs)"
            }
        } else {
            "Shallow mtime"
        };
        let left_title = format!(" vault  |  {mode_str}{scanning}");
        let right_title = "? Help  q Quit ";
        out.push_str(theme.header_bg);
        out.push_str(theme.header_fg);
        let pad = cols.saturating_sub(display_width(&left_title) + display_width(right_title));
        out.push_str(&truncate_to_width(&left_title, cols));
        if pad > 0 {
            for _ in 0..pad {
                out.push(' ');
            }
            out.push_str(right_title);
        }
        out.push_str(theme.reset);
        out.push_str("\x1b[K");

        // Row 1: Path breadcrumb bar for both panes
        out.push_str("\x1b[2;1H");
        self.render_path_bar(&mut out, 0, 0, left_w, &theme);
        out.push_str(theme.border);
        out.push('│');
        out.push_str(theme.reset);
        self.render_path_bar(&mut out, 1, split_col + 1, right_w, &theme);
        out.push_str("\x1b[K");

        // Row 2: Column headers for both panes
        out.push_str("\x1b[3;1H");
        self.render_col_header(&mut out, 0, 0, left_w, &theme);
        out.push_str(theme.border);
        out.push('│');
        out.push_str(theme.reset);
        self.render_col_header(&mut out, 1, split_col + 1, right_w, &theme);
        out.push_str("\x1b[K");

        // Rows 3..3+list_height: Pane entries
        for r in 0..list_height {
            out.push_str(&format!("\x1b[{};1H", list_top + r + 1));
            self.render_pane_row(&mut out, 0, r, left_w, &theme);
            out.push_str(theme.border);
            out.push('│');
            out.push_str(theme.reset);
            self.render_pane_row(&mut out, 1, r, right_w, &theme);
            out.push_str("\x1b[K");
        }

        // Row H-2: Info / Prompt / Status line
        out.push_str(&format!("\x1b[{};1H", rows - 1));
        self.render_info_bar(&mut out, cols, &theme);
        out.push_str("\x1b[K");

        // Row H-1: Clickable bottom action bar
        out.push_str(&format!("\x1b[{rows};1H"));
        self.render_action_bar(&mut out, cols, &theme);
        out.push_str("\x1b[K");

        if self.show_help {
            self.render_help_overlay(&mut out, rows, cols, &theme);
        }

        if matches!(
            self.prompt,
            Some(
                Prompt::Filter
                    | Prompt::Rename { .. }
                    | Prompt::Mkdir { .. }
                    | Prompt::NewFile { .. }
                    | Prompt::Goto { .. }
            )
        ) {
            out.push_str("\x1b[?25h");
        }

        term.write_str(&out);
    }

    fn render_path_bar(
        &mut self,
        out: &mut String,
        pane_idx: usize,
        col_offset: usize,
        width: usize,
        theme: &Theme,
    ) {
        let is_active = self.active == pane_idx;
        let bg = if is_active {
            theme.active_path_bg
        } else {
            theme.inactive_path_bg
        };
        let fg = if is_active {
            theme.active_path_fg
        } else {
            theme.inactive_path_fg
        };

        let dir = self.panes[pane_idx].dir.clone();
        let filter = self.panes[pane_idx].filter.clone();
        let marks_n = self.panes[pane_idx].marks.len();

        let mut segs: Vec<(String, PathBuf)> = Vec::new();
        let mut acc = PathBuf::new();
        for comp in dir.components() {
            match comp {
                Component::RootDir => {
                    acc.push("/");
                    segs.push(("/".into(), acc.clone()));
                }
                Component::Normal(s) => {
                    acc.push(s);
                    segs.push((s.to_string_lossy().into_owned(), acc.clone()));
                }
                _ => {}
            }
        }
        if segs.is_empty() {
            segs.push((dir.to_string_lossy().into_owned(), dir));
        }

        let suffix = match (filter.is_empty(), marks_n) {
            (false, 0) => format!(" [/{filter}]"),
            (false, n) => format!(" [/{filter} *{n}]"),
            (true, 0) => String::new(),
            (true, n) => format!(" [*{n}]"),
        };

        out.push_str(bg);
        out.push_str(fg);

        let avail = width.saturating_sub(display_width(&suffix) + 1);
        // Drop leading segments if path exceeds available width
        let mut start_idx = 0;
        loop {
            let total: usize = segs[start_idx..]
                .iter()
                .enumerate()
                .map(|(i, (lbl, _))| {
                    let sep = if i == 0 || (start_idx == 0 && i == 1 && segs[0].0 == "/") {
                        0
                    } else {
                        1
                    };
                    sep + display_width(lbl)
                })
                .sum::<usize>()
                + if start_idx > 0 { 2 } else { 0 };
            if total <= avail || start_idx + 1 >= segs.len() {
                break;
            }
            start_idx += 1;
        }

        let mut cur_col = 0usize;
        if width > 0 {
            out.push(' ');
            cur_col += 1;
        }
        if start_idx > 0 && cur_col + 2 <= width {
            out.push_str("…/");
            cur_col += 2;
        }
        for (i, (label, path)) in segs[start_idx..].iter().enumerate() {
            if i > 0 && !(start_idx == 0 && i == 1 && segs[0].0 == "/") && cur_col < width {
                out.push('/');
                cur_col += 1;
            }
            let rem = width.saturating_sub(cur_col + display_width(&suffix));
            if rem == 0 {
                break;
            }
            let shown = truncate_to_width(label, rem);
            let w = display_width(&shown);
            self.hitmap.breadcrumbs[pane_idx].push((
                col_offset + cur_col,
                col_offset + cur_col + w,
                path.clone(),
            ));
            out.push_str(&shown);
            cur_col += w;
        }
        if !suffix.is_empty() && cur_col < width {
            let shown = truncate_to_width(&suffix, width - cur_col);
            cur_col += display_width(&shown);
            out.push_str(&shown);
        }
        while cur_col < width {
            out.push(' ');
            cur_col += 1;
        }
        out.push_str(theme.reset);
    }

    fn render_col_header(
        &mut self,
        out: &mut String,
        pane_idx: usize,
        col_offset: usize,
        width: usize,
        theme: &Theme,
    ) {
        let p = &self.panes[pane_idx];
        let date_w = 13usize; // "Dec 15 16:45 " or "Dec 15  2025 "
        let size_w = 7usize;
        let show_meta = width >= date_w + size_w + 10;
        let name_w = if show_meta {
            width - date_w - size_w - 2
        } else {
            width
        };

        let arrow_for = |k: SortKey| -> &'static str {
            if p.sort_key == k {
                p.sort_dir.arrow()
            } else {
                ""
            }
        };

        let name_lbl = format!(" Name{}", arrow_for(SortKey::Name));
        let size_lbl = format!("Size{}", arrow_for(SortKey::Size));
        let date_lbl = format!(
            "{}{}",
            if self.use_deep { "Modified*" } else { "Modified" },
            arrow_for(SortKey::Modified)
        );

        out.push_str(theme.col_hdr);
        if show_meta {
            out.push_str(&pad_right(&name_lbl, name_w));
            out.push(' ');
            out.push_str(&pad_left(&size_lbl, size_w));
            out.push(' ');
            out.push_str(&pad_left(&date_lbl, date_w));

            self.hitmap.headers[pane_idx].push((col_offset, col_offset + name_w, SortKey::Name));
            self.hitmap.headers[pane_idx].push((
                col_offset + name_w + 1,
                col_offset + name_w + 1 + size_w,
                SortKey::Size,
            ));
            self.hitmap.headers[pane_idx].push((
                col_offset + name_w + 1 + size_w + 1,
                col_offset + width,
                SortKey::Modified,
            ));
        } else {
            out.push_str(&pad_right(&name_lbl, width));
            self.hitmap.headers[pane_idx].push((col_offset, col_offset + width, SortKey::Name));
        }
        out.push_str(theme.reset);
    }

    fn render_pane_row(
        &self,
        out: &mut String,
        pane_idx: usize,
        rel_row: usize,
        width: usize,
        theme: &Theme,
    ) {
        let p = &self.panes[pane_idx];
        if rel_row == 0 {
            if let Some(err) = &p.error {
                out.push_str(theme.status_err);
                out.push_str(&pad_right(&format!(" Error: {err}"), width));
                out.push_str(theme.reset);
                return;
            }
            if p.visible.is_empty() {
                out.push_str(theme.dim);
                let msg = if p.filter.is_empty() {
                    " (empty)"
                } else {
                    " (no matches)"
                };
                out.push_str(&pad_right(msg, width));
                out.push_str(theme.reset);
                return;
            }
        }

        let entry_idx = p.scroll + rel_row;
        let Some(&all_idx) = p.visible.get(entry_idx) else {
            for _ in 0..width {
                out.push(' ');
            }
            return;
        };
        let entry = &p.all_entries[all_idx];
        let is_cursor = entry_idx == p.cursor;
        let is_active = self.active == pane_idx;
        let is_marked = p.marks.contains(&entry.path);

        let date_w = 13usize;
        let size_w = 7usize;
        let show_meta = width >= date_w + size_w + 10;
        let name_w = if show_meta {
            width - date_w - size_w - 2
        } else {
            width
        };

        let prefix = if is_marked { "*" } else { " " };
        let mut display_name = String::with_capacity(entry.name.len() + 3);
        display_name.push_str(prefix);
        display_name.push_str(&entry.name);
        if entry.is_dir {
            display_name.push('/');
        } else if entry.is_symlink {
            display_name.push('@');
        }

        if is_cursor {
            out.push_str(if is_active {
                theme.cursor_active
            } else {
                theme.cursor_inactive
            });
        } else if is_marked {
            out.push_str(theme.mark_fg);
        } else if entry.is_dir {
            out.push_str(theme.dir_fg);
        } else if entry.is_symlink {
            out.push_str(theme.link_fg);
        }

        if show_meta {
            out.push_str(&pad_right(&display_name, name_w));
            if !is_cursor {
                out.push_str(theme.reset);
                out.push_str(theme.dim);
            }
            out.push(' ');
            let size_str = if entry.is_dir {
                "<DIR>".to_string()
            } else {
                format_size(entry.size)
            };
            out.push_str(&pad_left(&size_str, size_w));
            out.push(' ');
            let ts = entry.effective_mtime(self.use_deep);
            let mut date_str = format_mtime_short(ts);
            if entry.scanning && self.use_deep {
                date_str.push('~');
            } else {
                date_str.push(' ');
            }
            out.push_str(&pad_left(&date_str, date_w));
        } else {
            out.push_str(&pad_right(&display_name, width));
        }
        out.push_str(theme.reset);
    }

    fn render_info_bar(&self, out: &mut String, cols: usize, theme: &Theme) {
        if let Some(prompt) = &self.prompt {
            let line = match prompt {
                Prompt::Filter => format!(" Filter: {}", self.panes[self.active].filter),
                Prompt::Rename { input, .. } => format!(" Rename to: {input}"),
                Prompt::Mkdir { input } => format!(" New directory: {input}"),
                Prompt::NewFile { input } => format!(" New file: {input}"),
                Prompt::Goto { input } => format!(" Go to path: {input}"),
                Prompt::ConfirmTrash { paths } => {
                    format!(" Move {} item(s) to Trash? [y/N] ", paths.len())
                }
                Prompt::ConfirmDelete { paths } => {
                    format!(" PERMANENTLY delete {} item(s)? [y/N] ", paths.len())
                }
                Prompt::ConfirmCopy { paths, dst } => format!(
                    " Copy {} item(s) to {}? [y/N] ",
                    paths.len(),
                    dst.display()
                ),
                Prompt::ConfirmMove { paths, dst } => format!(
                    " Move {} item(s) to {}? [y/N] ",
                    paths.len(),
                    dst.display()
                ),
            };
            out.push_str(theme.active_path_bg);
            out.push_str(theme.active_path_fg);
            out.push_str(&truncate_to_width(&line, cols));
            let w = display_width(&line).min(cols);
            for _ in w..cols {
                out.push(' ');
            }
            out.push_str(theme.reset);
            return;
        }

        if let Some((msg, is_err)) = &self.status {
            if *is_err {
                out.push_str(theme.status_err);
            } else {
                out.push_str(theme.header_fg);
            }
            out.push_str(&pad_right(&format!(" {msg}"), cols));
            out.push_str(theme.reset);
            return;
        }

        let p = &self.panes[self.active];
        let info = if let Some(e) = p.selected() {
            let mode = format_mode(e.mode);
            let ts = format_mtime_full(e.effective_mtime(self.use_deep));
            let deep_note = if self.use_deep && e.is_dir {
                if e.deep_mtime.is_some_and(|dm| dm > e.mtime) {
                    " (deep)"
                } else if e.scanning {
                    " (scanning)"
                } else {
                    ""
                }
            } else {
                ""
            };
            let link = e
                .symlink_target
                .as_deref()
                .map(|t| format!(" -> {t}"))
                .unwrap_or_default();
            format!(
                " {}  {}  {}{}{}   [{}/{}]",
                mode,
                if e.is_dir {
                    "DIR".into()
                } else {
                    format_size(e.size)
                },
                ts,
                deep_note,
                link,
                p.cursor + 1,
                p.visible.len()
            )
        } else {
            format!(" {} items", p.visible.len())
        };
        out.push_str(theme.dim);
        out.push_str(&pad_right(&info, cols));
        out.push_str(theme.reset);
    }

    fn render_action_bar(&mut self, out: &mut String, cols: usize, theme: &Theme) {
        let buttons: &[(&str, &str, BarAction)] = &[
            ("c", "Copy", BarAction::Copy),
            ("m", "Move", BarAction::Move),
            ("r", "Ren", BarAction::Rename),
            ("+", "Mkdir", BarAction::Mkdir),
            ("d", "Trash", BarAction::Trash),
            ("e", "Edit", BarAction::Edit),
            (
                "t",
                if self.use_deep { "Deep*" } else { "Deep" },
                BarAction::ToggleDeep,
            ),
            (
                "b",
                if self.skip_build_cache {
                    "NoCache*"
                } else {
                    "AllDirs"
                },
                BarAction::ToggleSkipCache,
            ),
            (
                ".",
                if self.show_hidden { "Dot*" } else { "Dot" },
                BarAction::ToggleHidden,
            ),
            ("?", "Help", BarAction::Help),
            ("q", "Quit", BarAction::Quit),
        ];

        out.push_str(theme.bar_bg);
        let mut cur_col = 0usize;
        for &(k, lbl, act) in buttons {
            let seg_w = 1 + k.len() + 1 + lbl.len() + 1;
            if cur_col + seg_w > cols {
                break;
            }
            let start = cur_col;
            out.push(' ');
            out.push_str(theme.bar_key);
            out.push_str(k);
            out.push(':');
            out.push_str(theme.bar_fg);
            out.push_str(lbl);
            out.push(' ');
            cur_col += seg_w;
            self.hitmap.bar_buttons.push((start, cur_col, act));
        }
        while cur_col < cols {
            out.push(' ');
            cur_col += 1;
        }
        out.push_str(theme.reset);
    }

    fn render_help_overlay(&self, out: &mut String, rows: usize, cols: usize, theme: &Theme) {
        let lines = [
            " vault — Keybindings & Mouse ",
            "",
            " Navigation (Arrows + Emacs) ",
            "   Up/Down, C-p/C-n      Move cursor",
            "   Left/Right, C-b/C-f   Parent dir / Enter or Open",
            "   PgUp/PgDn, M-v/C-v    Page up / down",
            "   Home/End, M-</M->     Top / bottom",
            "   Tab, C-x o            Switch pane",
            "   =  /  S               Sync other pane / Swap panes",
            "   ~  /  G (C-x C-f)     Home / Go to path",
            "",
            " Sorting & Deep Modified Time ",
            "   s  /  R               Cycle sort (Modified/Name/Size) / Reverse",
            "   t                     Toggle Deep vs Shallow folder mtime",
            "   b                     Toggle skipping build/cache dirs",
            "   g  /  .               Toggle folders-first / Hidden files",
            "   / (C-s)  /  C-g       Filter pane / Clear filter or marks",
            "   u (C-l)               Refresh & rescan deep mtimes",
            "",
            " File Operations ",
            "   Space, C-Space / M-a  Mark item / Mark all",
            "   c (F5) / m (F6)       Copy / Move to other pane",
            "   r (F2) / + (F7) / n   Rename / New dir / New file",
            "   d (Del, F8) / D       Move to Trash / Permanent delete",
            "   e  /  o               Edit ($EDITOR, vmacs, vi) / xdg-open",
            "   w (M-w) / W           Copy path / Copy file:// URI",
            "   q, C-x C-c            Quit",
            "",
            " Mouse: Click select, Double-click open, Ctrl-click mark,",
            "        Scroll wheel, Click breadcrumbs, headers, or bottom bar.",
            "                  Press any key to close.",
        ];
        let box_w = 66usize.min(cols.saturating_sub(2));
        let box_h = (lines.len() + 2).min(rows.saturating_sub(2));
        let top = (rows.saturating_sub(box_h)) / 2;
        let left = (cols.saturating_sub(box_w)) / 2;

        out.push_str(theme.header_bg);
        out.push_str(theme.header_fg);
        for r in 0..box_h {
            out.push_str(&format!("\x1b[{};{}H", top + r + 1, left + 1));
            if r == 0 || r + 1 == box_h {
                out.push('┌');
                for _ in 0..box_w.saturating_sub(2) {
                    out.push('─');
                }
                if box_w >= 2 {
                    out.push('┐');
                }
            } else {
                let text = lines.get(r - 1).copied().unwrap_or("");
                out.push('│');
                out.push_str(&pad_right(text, box_w.saturating_sub(2)));
                if box_w >= 2 {
                    out.push('│');
                }
            }
        }
        out.push_str(theme.reset);
    }
}

unsafe extern "C" {
    fn wcwidth(c: libc::wchar_t) -> libc::c_int;
}

fn char_width(c: char) -> usize {
    if c.is_ascii() {
        return 1;
    }
    let w = unsafe { wcwidth(c as libc::wchar_t) };
    if w < 0 { 1 } else { w as usize }
}

fn display_width(s: &str) -> usize {
    s.chars().map(char_width).sum()
}

fn truncate_to_width(s: &str, max_w: usize) -> String {
    if display_width(s) <= max_w {
        return s.replace(char::is_control, "�");
    }
    if max_w == 0 {
        return String::new();
    }
    let mut out = String::new();
    let mut w = 0;
    for c in s.chars() {
        let cw = char_width(c);
        if w + cw + 1 > max_w {
            out.push('…');
            break;
        }
        out.push(if c.is_control() { '�' } else { c });
        w += cw;
    }
    out
}

fn pad_right(s: &str, width: usize) -> String {
    let mut out = truncate_to_width(s, width);
    let w = display_width(&out);
    for _ in w..width {
        out.push(' ');
    }
    out
}

fn pad_left(s: &str, width: usize) -> String {
    let t = truncate_to_width(s, width);
    let w = display_width(&t);
    let mut out = String::with_capacity(width);
    for _ in w..width {
        out.push(' ');
    }
    out.push_str(&t);
    out
}

pub fn run(left: PathBuf, right: PathBuf) -> io::Result<()> {
    let term = Terminal::new()?;
    let mut app = App::new(left, right);
    let mut needs_render = true;

    while !app.quit {
        if app.poll_deep_results() {
            needs_render = true;
        }
        if needs_render {
            app.render(&term);
            needs_render = false;
        }

        let timeout = if app.engine.has_pending() { 50 } else { -1 };
        match read_key_timeout(&term, timeout) {
            None => break,
            Some(Key::Timeout) => {
                if app.poll_deep_results() {
                    needs_render = true;
                }
            }
            Some(key) => {
                app.handle_key(key, &term);
                needs_render = true;
            }
        }
    }
    Ok(())
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filenames_cannot_emit_terminal_controls() {
        assert_eq!(truncate_to_width("a\x1b[H\nb", 10), "a�[H�b");
        assert_eq!(truncate_to_width("a\x1b[H\nb", 3), "a�…");
    }
}
