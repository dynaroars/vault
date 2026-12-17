use std::collections::{HashMap, VecDeque};
use std::ffi::OsStr;
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, mpsc};
use std::thread;

const MAX_DEPTH: usize = 12;
const MAX_ENTRIES: usize = 25_000;

const SKIP_DIRS: &[&str] = &[
    "target",
    "node_modules",
    ".git",
    ".hg",
    ".svn",
    ".venv",
    "venv",
    "__pycache__",
    ".cache",
    ".cargo",
    ".npm",
    ".mypy_cache",
    ".pytest_cache",
    ".ruff_cache",
    ".next",
    ".nuxt",
    "dist",
    "build",
    ".gradle",
    ".idea",
    ".tox",
    ".zig-cache",
    "zig-out",
    ".lake",
];

fn is_skipped_dir(name: &OsStr) -> bool {
    name.to_str().is_some_and(|s| SKIP_DIRS.contains(&s))
}

fn is_virtual_fs_path(path: &Path) -> bool {
    matches!(
        path.to_str(),
        Some("/proc" | "/sys" | "/dev" | "/run")
    )
}

pub fn compute_deep_mtime(root: &Path, skip_build_cache: bool) -> Option<i64> {
    if is_virtual_fs_path(root) {
        return fs::symlink_metadata(root).ok().map(|m| m.mtime());
    }
    let root_meta = fs::symlink_metadata(root).ok()?;
    let root_dev = root_meta.dev();
    let mut max_mtime = root_meta.mtime();
    if !root_meta.is_dir() {
        return Some(max_mtime);
    }

    let mut stack: Vec<(PathBuf, usize)> = vec![(root.to_path_buf(), 0)];
    let mut seen: usize = 0;

    while let Some((dir, depth)) = stack.pop() {
        let Ok(rd) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in rd.flatten() {
            seen += 1;
            if seen > MAX_ENTRIES {
                return Some(max_mtime);
            }
            let Ok(ft) = entry.file_type() else {
                continue;
            };
            let is_dir = ft.is_dir(); // does not follow symlinks
            if is_dir && skip_build_cache && is_skipped_dir(&entry.file_name()) {
                continue;
            }
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            let m = meta.mtime();
            if m > max_mtime {
                max_mtime = m;
            }
            if is_dir && depth < MAX_DEPTH && meta.dev() == root_dev {
                let p = entry.path();
                if !is_virtual_fs_path(&p) {
                    stack.push((p, depth + 1));
                }
            }
        }
    }

    Some(max_mtime)
}

struct ScanJob {
    id: u64,
    dir: PathBuf,
    skip_build_cache: bool,
}

pub struct ScanResult {
    id: u64,
    pub dir: PathBuf,
    pub skip_build_cache: bool,
    pub mtime: Option<i64>,
}

struct SharedQueue {
    jobs: VecDeque<ScanJob>,
    shutdown: bool,
}

pub struct DeepMtimeEngine {
    queue: Arc<(Mutex<SharedQueue>, Condvar)>,
    rx: mpsc::Receiver<ScanResult>,
    cache: HashMap<(PathBuf, bool), i64>,
    in_flight: HashMap<(PathBuf, bool), u64>,
    next_id: u64,
}

impl DeepMtimeEngine {
    pub fn new() -> Self {
        let queue = Arc::new((
            Mutex::new(SharedQueue {
                jobs: VecDeque::new(),
                shutdown: false,
            }),
            Condvar::new(),
        ));
        let (tx, rx) = mpsc::channel();

        for _ in 0..2 {
            let q = Arc::clone(&queue);
            let tx = tx.clone();
            thread::spawn(move || {
                loop {
                    let job = {
                        let (lock, cvar) = &*q;
                        let mut guard = lock.lock().unwrap();
                        while guard.jobs.is_empty() && !guard.shutdown {
                            guard = cvar.wait(guard).unwrap();
                        }
                        if guard.shutdown {
                            return;
                        }
                        guard.jobs.pop_front()
                    };
                    if let Some(job) = job {
                        let _ = tx.send(ScanResult {
                            id: job.id,
                            mtime: compute_deep_mtime(&job.dir, job.skip_build_cache),
                            dir: job.dir,
                            skip_build_cache: job.skip_build_cache,
                        });
                    }
                }
            });
        }

        Self {
            queue,
            rx,
            cache: HashMap::new(),
            in_flight: HashMap::new(),
            next_id: 0,
        }
    }

    pub fn get_cached(&self, dir: &Path, skip_build_cache: bool) -> Option<i64> {
        self.cache.get(&(dir.to_path_buf(), skip_build_cache)).copied()
    }

    pub fn request(&mut self, dir: PathBuf, skip_build_cache: bool) {
        let key = (dir.clone(), skip_build_cache);
        if self.cache.contains_key(&key) || self.in_flight.contains_key(&key) {
            return;
        }
        self.next_id += 1;
        self.in_flight.insert(key, self.next_id);
        let (lock, cvar) = &*self.queue;
        let mut guard = lock.lock().unwrap();
        guard.jobs.push_back(ScanJob {
            id: self.next_id,
            dir,
            skip_build_cache,
        });
        cvar.notify_one();
    }

    pub fn drain_results(&mut self) -> Vec<ScanResult> {
        let mut out = Vec::new();
        while let Ok(res) = self.rx.try_recv() {
            let key = (res.dir.clone(), res.skip_build_cache);
            if self.in_flight.get(&key) != Some(&res.id) {
                continue;
            }
            self.in_flight.remove(&key);
            if let Some(mtime) = res.mtime {
                self.cache.insert(key, mtime);
            }
            out.push(res);
        }
        out
    }

    pub fn has_pending(&self) -> bool {
        !self.in_flight.is_empty()
    }

    pub fn clear_cache(&mut self) {
        self.cache.clear();
        self.in_flight.clear();
        let (lock, _) = &*self.queue;
        let mut guard = lock.lock().unwrap();
        guard.jobs.clear();
    }

    pub fn invalidate_under(&mut self, path: &Path) {
        self.cache
            .retain(|(k, _), _| !k.starts_with(path) && !path.starts_with(k));
        self.in_flight
            .retain(|(k, _), _| !k.starts_with(path) && !path.starts_with(k));
        self.queue.0.lock().unwrap().jobs.retain(|job| {
            !job.dir.starts_with(path) && !path.starts_with(&job.dir)
        });
    }
}

impl Drop for DeepMtimeEngine {
    fn drop(&mut self) {
        let (lock, cvar) = &*self.queue;
        if let Ok(mut guard) = lock.lock() {
            guard.shutdown = true;
            guard.jobs.clear();
            cvar.notify_all();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn set_file_mtime(path: &Path, secs: i64) {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;
        let cpath = CString::new(path.as_os_str().as_bytes()).unwrap();
        let times = [
            libc::timespec {
                tv_sec: secs,
                tv_nsec: 0,
            },
            libc::timespec {
                tv_sec: secs,
                tv_nsec: 0,
            },
        ];
        unsafe {
            libc::utimensat(libc::AT_FDCWD, cpath.as_ptr(), times.as_ptr(), 0);
        }
    }

    #[test]
    fn deep_mtime_bubbles_up_and_skips_build_dirs() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("vault_deep_mtime_test_{nanos}"));
        let inner = root.join("a").join("b");
        let target_dir = root.join("target");
        fs::create_dir_all(&inner).unwrap();
        fs::create_dir_all(&target_dir).unwrap();

        let nested_file = inner.join("note.txt");
        fs::write(&nested_file, "hello").unwrap();
        let build_file = target_dir.join("artifact.o");
        fs::write(&build_file, "obj").unwrap();

        // Set outer dirs to old timestamp, nested file to newer, build file to newest.
        set_file_mtime(&nested_file, 1_700_000_500);
        set_file_mtime(&build_file, 1_700_009_999);
        set_file_mtime(&inner, 1_700_000_100);
        set_file_mtime(&root.join("a"), 1_700_000_100);
        set_file_mtime(&target_dir, 1_700_000_100);
        set_file_mtime(&root, 1_700_000_100);

        // Skipping build/cache dirs: should pick nested_file (1_700_000_500), ignoring target/artifact.o
        assert_eq!(compute_deep_mtime(&root, true), Some(1_700_000_500));
        // Not skipping build/cache dirs: should pick target/artifact.o (1_700_009_999)
        assert_eq!(compute_deep_mtime(&root, false), Some(1_700_009_999));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn missing_directory_completes_and_can_be_retried() {
        let mut engine = DeepMtimeEngine::new();
        let dir = std::env::temp_dir().join(format!("vault_missing_{}", std::process::id()));
        engine.request(dir.clone(), false);
        engine.clear_cache();
        engine.request(dir.clone(), false);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        let mut results = Vec::new();
        while engine.has_pending() && std::time::Instant::now() < deadline {
            results.extend(engine.drain_results());
            thread::sleep(std::time::Duration::from_millis(1));
        }
        assert!(!engine.has_pending());
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].id, 2);
        assert!(engine.get_cached(&dir, false).is_none());
    }
}
