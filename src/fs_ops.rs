use std::cmp::Ordering;
use std::env;
use std::ffi::CString;
use std::fs;
use std::io::{self, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

#[derive(Debug, Clone)]
pub struct Entry {
    pub name: String,
    pub path: PathBuf,
    pub is_dir: bool,
    pub is_symlink: bool,
    pub symlink_target: Option<String>,
    pub size: u64,
    pub mode: u32,
    pub mtime: i64,
    pub deep_mtime: Option<i64>,
    pub scanning: bool,
}

impl Entry {
    pub fn effective_mtime(&self, use_deep: bool) -> i64 {
        if use_deep && self.is_dir {
            self.deep_mtime.unwrap_or(self.mtime)
        } else {
            self.mtime
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortKey {
    Modified,
    Name,
    Size,
}

impl SortKey {
    pub fn next(self) -> Self {
        match self {
            SortKey::Modified => SortKey::Name,
            SortKey::Name => SortKey::Size,
            SortKey::Size => SortKey::Modified,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            SortKey::Modified => "Modified",
            SortKey::Name => "Name",
            SortKey::Size => "Size",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortDir {
    Asc,
    Desc,
}

impl SortDir {
    pub fn toggle(self) -> Self {
        match self {
            SortDir::Asc => SortDir::Desc,
            SortDir::Desc => SortDir::Asc,
        }
    }

    pub fn arrow(self) -> &'static str {
        match self {
            SortDir::Asc => "↑",
            SortDir::Desc => "↓",
        }
    }
}

pub fn read_directory(dir: &Path, show_hidden: bool) -> io::Result<Vec<Entry>> {
    let mut entries = Vec::new();
    for item in fs::read_dir(dir)? {
        let Ok(de) = item else { continue };
        let name = de.file_name().to_string_lossy().into_owned();
        if !show_hidden && name.starts_with('.') {
            continue;
        }
        let path = de.path();
        let Ok(lmeta) = fs::symlink_metadata(&path) else {
            continue;
        };
        let is_symlink = lmeta.file_type().is_symlink();
        let symlink_target = if is_symlink {
            fs::read_link(&path)
                .ok()
                .map(|t| t.to_string_lossy().into_owned())
        } else {
            None
        };
        // For symlinks, check target metadata for is_dir/size if available
        let target_meta = if is_symlink {
            fs::metadata(&path).ok()
        } else {
            None
        };
        let is_dir = target_meta
            .as_ref()
            .map(|m| m.is_dir())
            .unwrap_or_else(|| lmeta.is_dir());
        let size = target_meta
            .as_ref()
            .map(|m| m.len())
            .unwrap_or_else(|| lmeta.len());

        entries.push(Entry {
            name,
            path,
            is_dir,
            is_symlink,
            symlink_target,
            size,
            mode: lmeta.mode(),
            mtime: lmeta.mtime(),
            deep_mtime: None,
            scanning: false,
        });
    }
    Ok(entries)
}

pub fn sort_entries(
    entries: &mut [Entry],
    key: SortKey,
    dir: SortDir,
    use_deep: bool,
    dirs_first: bool,
) {
    entries.sort_by(|a, b| {
        if dirs_first && a.is_dir != b.is_dir {
            return if a.is_dir {
                Ordering::Less
            } else {
                Ordering::Greater
            };
        }
        let ord = match key {
            SortKey::Modified => a
                .effective_mtime(use_deep)
                .cmp(&b.effective_mtime(use_deep))
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())),
            SortKey::Name => a
                .name
                .to_lowercase()
                .cmp(&b.name.to_lowercase())
                .then_with(|| a.name.cmp(&b.name)),
            SortKey::Size => a
                .size
                .cmp(&b.size)
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())),
        };
        match dir {
            SortDir::Asc => ord,
            SortDir::Desc => ord.reverse(),
        }
    });
}

pub fn rename_new(src: &Path, dst: &Path) -> io::Result<()> {
    if src == dst {
        return Ok(());
    }
    let src = CString::new(src.as_os_str().as_bytes())?;
    let dst = CString::new(dst.as_os_str().as_bytes())?;
    let result = unsafe {
        libc::renameat2(
            libc::AT_FDCWD,
            src.as_ptr(),
            libc::AT_FDCWD,
            dst.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    };
    if result == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

fn available(path: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(false),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(true),
        Err(e) => Err(e),
    }
}

fn check_destination(src: &Path, dst_dir: &Path) -> io::Result<()> {
    if fs::symlink_metadata(src)?.is_dir()
        && dst_dir.canonicalize()?.starts_with(src.canonicalize()?)
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "destination is inside source",
        ));
    }
    Ok(())
}

fn unique_dest_path(src: &Path, dst_dir: &Path) -> io::Result<PathBuf> {
    check_destination(src, dst_dir)?;
    let name = src.file_name().ok_or(io::ErrorKind::InvalidInput)?;
    let candidate = dst_dir.join(name);
    if available(&candidate)? {
        return Ok(candidate);
    }
    let path = Path::new(name);
    let ext = path
        .extension()
        .filter(|_| !name.as_bytes().starts_with(b"."));
    let mut i = 0u64;
    loop {
        i += 1;
        let mut copy = if ext.is_some() {
            path.file_stem().unwrap_or(name)
        } else {
            name
        }
        .to_owned();
        if i == 1 {
            copy.push(" (copy)");
        } else {
            copy.push(format!(" (copy {i})"));
        }
        if let Some(ext) = ext {
            copy.push(".");
            copy.push(ext);
        }
        let dest = dst_dir.join(copy);
        if available(&dest)? {
            return Ok(dest);
        }
    }
}

fn copy_recursive(src: &Path, dst: &Path) -> io::Result<()> {
    let meta = fs::symlink_metadata(src)?;
    if meta.is_symlink() {
        return std::os::unix::fs::symlink(fs::read_link(src)?, dst);
    }
    if meta.is_dir() {
        fs::DirBuilder::new().mode(0o700).create(dst)?;
        let result = (|| {
            for entry in fs::read_dir(src)? {
                let entry = entry?;
                copy_recursive(&entry.path(), &dst.join(entry.file_name()))?;
            }
            fs::set_permissions(dst, fs::Permissions::from_mode(meta.mode() & 0o777))
        })();
        if result.is_err() {
            let _ = fs::remove_dir_all(dst);
        }
        result
    } else if meta.is_file() {
        let mut input = fs::File::open(src)?;
        let mut output = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(dst)?;
        let result = io::copy(&mut input, &mut output)
            .and_then(|_| output.set_permissions(fs::Permissions::from_mode(meta.mode() & 0o777)));
        if result.is_err() {
            let _ = fs::remove_file(dst);
        }
        result
    } else {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "cannot copy special file",
        ))
    }
}

pub fn copy_to_dir(src: &Path, dst_dir: &Path) -> io::Result<PathBuf> {
    let dst = unique_dest_path(src, dst_dir)?;
    copy_recursive(src, &dst)?;
    Ok(dst)
}

pub fn move_to_dir(src: &Path, dst_dir: &Path) -> io::Result<PathBuf> {
    if src.parent() == Some(dst_dir) {
        return Ok(src.to_path_buf());
    }
    let dst = unique_dest_path(src, dst_dir)?;
    match rename_new(src, &dst) {
        Ok(()) => Ok(dst),
        Err(e) if e.raw_os_error() == Some(libc::EXDEV) => {
            copy_recursive(src, &dst)?;
            delete_permanent(src)?;
            Ok(dst)
        }
        Err(e) => Err(e),
    }
}

pub fn delete_permanent(path: &Path) -> io::Result<()> {
    let lmeta = fs::symlink_metadata(path)?;
    if lmeta.is_dir() && !lmeta.file_type().is_symlink() {
        fs::remove_dir_all(path)
    } else {
        fs::remove_file(path)
    }
}

fn percent_encode_path(path: &Path) -> String {
    let mut out = String::new();
    for &b in path.as_os_str().as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'/' | b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn trash_root() -> io::Result<PathBuf> {
    if let Ok(xdg) = env::var("XDG_DATA_HOME")
        && !xdg.is_empty()
    {
        return Ok(PathBuf::from(xdg).join("Trash"));
    }
    let home =
        env::var("HOME").map_err(|_| io::Error::new(io::ErrorKind::NotFound, "HOME not set"))?;
    Ok(PathBuf::from(home).join(".local/share/Trash"))
}

pub fn trash_path(src: &Path) -> io::Result<PathBuf> {
    trash_into(src, &trash_root()?)
}

fn trash_into(src: &Path, trash: &Path) -> io::Result<PathBuf> {
    let files_dir = trash.join("files");
    let info_dir = trash.join("info");
    fs::create_dir_all(&files_dir)?;
    fs::create_dir_all(&info_dir)?;

    let abs_src = if src.is_absolute() {
        src.to_path_buf()
    } else {
        env::current_dir()?.join(src)
    };
    let base_name = abs_src
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "invalid filename"))?;
    check_destination(&abs_src, &files_dir)?;
    check_destination(&abs_src, &info_dir)?;
    let mut name = base_name.to_owned();
    let mut counter = 1u32;
    let (dest_path, info_path) = loop {
        let dest = files_dir.join(&name);
        let mut info_name = name.clone();
        info_name.push(".trashinfo");
        let info = info_dir.join(info_name);
        if available(&dest)? && available(&info)? {
            break (dest, info);
        }
        name = base_name.to_owned();
        name.push(format!(".{counter}"));
        counter += 1;
    };
    let del_date = format_iso8601_now();
    let encoded = percent_encode_path(&abs_src);
    let info_content = format!("[Trash Info]\nPath={encoded}\nDeletionDate={del_date}\n");
    let mut info = fs::File::create_new(&info_path)?;
    if let Err(e) = info.write_all(info_content.as_bytes()) {
        let _ = fs::remove_file(&info_path);
        return Err(e);
    }

    match rename_new(&abs_src, &dest_path) {
        Ok(()) => Ok(dest_path),
        Err(e) if e.raw_os_error() == Some(libc::EXDEV) => {
            if let Err(ce) = copy_recursive(&abs_src, &dest_path) {
                let _ = fs::remove_file(&info_path);
                return Err(ce);
            }
            // The trash copy is complete even if removing the original fails.
            delete_permanent(&abs_src)?;
            Ok(dest_path)
        }
        Err(e) => {
            let _ = fs::remove_file(&info_path);
            Err(e)
        }
    }
}

pub fn open_external(path: &Path) -> io::Result<()> {
    let mut child = Command::new("xdg-open")
        .arg(path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

pub fn copy_to_clipboard(text: &str, mime: Option<&str>) -> io::Result<()> {
    let candidates: &[(&str, &[&str])] = match mime {
        Some(m) => &[
            ("wl-copy", &["--type", m]),
            ("xclip", &["-selection", "clipboard", "-t", m]),
        ],
        None => &[
            ("wl-copy", &[]),
            ("xclip", &["-selection", "clipboard"]),
            ("xsel", &["--clipboard", "--input"]),
        ],
    };
    for (bin, args) in candidates {
        if let Ok(mut child) = Command::new(bin)
            .args(*args)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        {
            if let Some(mut stdin) = child.stdin.take() {
                let _ = stdin.write_all(text.as_bytes());
            }
            if let Ok(status) = child.wait()
                && status.success()
            {
                return Ok(());
            }
        }
    }
    Err(io::Error::new(
        io::ErrorKind::NotFound,
        "no clipboard tool found (install wl-copy or xclip)",
    ))
}

pub fn file_uri(path: &Path) -> String {
    format!("file://{}", percent_encode_path(path))
}

pub fn format_size(bytes: u64) -> String {
    const UNITS: &[&str] = &["B", "K", "M", "G", "T"];
    if bytes < 1024 {
        return format!("{bytes}B");
    }
    let mut val = bytes as f64;
    let mut idx = 0;
    while val >= 1024.0 && idx + 1 < UNITS.len() {
        val /= 1024.0;
        idx += 1;
    }
    if val >= 100.0 {
        format!("{val:.0}{}", UNITS[idx])
    } else {
        format!("{val:.1}{}", UNITS[idx])
    }
}

fn localtime(secs: i64) -> libc::tm {
    let t = secs as libc::time_t;
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    unsafe {
        libc::localtime_r(&t, &mut tm);
    }
    tm
}

fn now_secs() -> i64 {
    unsafe { libc::time(std::ptr::null_mut()) as i64 }
}

fn format_iso8601_now() -> String {
    let tm = localtime(now_secs());
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}",
        tm.tm_year + 1900,
        tm.tm_mon + 1,
        tm.tm_mday,
        tm.tm_hour,
        tm.tm_min,
        tm.tm_sec
    )
}

pub fn format_mtime_short(secs: i64) -> String {
    let tm = localtime(secs);
    let now_tm = localtime(now_secs());
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let mon = MONTHS.get(tm.tm_mon as usize).copied().unwrap_or("???");
    if tm.tm_year == now_tm.tm_year {
        format!("{mon} {:2} {:02}:{:02}", tm.tm_mday, tm.tm_hour, tm.tm_min)
    } else {
        format!("{mon} {:2}  {:04}", tm.tm_mday, tm.tm_year + 1900)
    }
}

pub fn format_mtime_full(secs: i64) -> String {
    let tm = localtime(secs);
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
        tm.tm_year + 1900,
        tm.tm_mon + 1,
        tm.tm_mday,
        tm.tm_hour,
        tm.tm_min,
        tm.tm_sec
    )
}

pub fn format_mode(mode: u32) -> String {
    let ft = match mode & libc::S_IFMT {
        libc::S_IFDIR => 'd',
        libc::S_IFLNK => 'l',
        _ => '-',
    };
    let bits = [
        (0o400, 'r'),
        (0o200, 'w'),
        (0o100, 'x'),
        (0o040, 'r'),
        (0o020, 'w'),
        (0o010, 'x'),
        (0o004, 'r'),
        (0o002, 'w'),
        (0o001, 'x'),
    ];
    let mut s = String::with_capacity(10);
    s.push(ft);
    for (mask, ch) in bits {
        s.push(if (mode & mask) != 0 { ch } else { '-' });
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn format_size_works() {
        assert_eq!(format_size(0), "0B");
        assert_eq!(format_size(512), "512B");
        assert_eq!(format_size(1536), "1.5K");
        assert_eq!(format_size(1024 * 1024), "1.0M");
    }

    #[test]
    fn sort_entries_uses_deep_mtime() {
        let mut entries = vec![
            Entry {
                name: "old_dir".into(),
                path: PathBuf::from("/old_dir"),
                is_dir: true,
                is_symlink: false,
                symlink_target: None,
                size: 4096,
                mode: 0o40755,
                mtime: 200,
                deep_mtime: Some(200),
                scanning: false,
            },
            Entry {
                name: "nested_updated_dir".into(),
                path: PathBuf::from("/nested_updated_dir"),
                is_dir: true,
                is_symlink: false,
                symlink_target: None,
                size: 4096,
                mode: 0o40755,
                mtime: 100,
                deep_mtime: Some(500),
                scanning: false,
            },
        ];

        sort_entries(&mut entries, SortKey::Modified, SortDir::Desc, true, true);
        assert_eq!(entries[0].name, "nested_updated_dir");

        sort_entries(&mut entries, SortKey::Modified, SortDir::Desc, false, true);
        assert_eq!(entries[0].name, "old_dir");
    }

    #[test]
    fn copy_and_move_handle_duplicates() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = env::temp_dir().join(format!("vault_fs_ops_test_{nanos}"));
        let src_dir = root.join("src");
        let dst_dir = root.join("dst");
        fs::create_dir_all(&src_dir).unwrap();
        fs::create_dir_all(&dst_dir).unwrap();

        let f = src_dir.join("a.txt");
        fs::write(&f, "hello").unwrap();

        let c1 = copy_to_dir(&f, &dst_dir).unwrap();
        assert_eq!(c1.file_name().unwrap(), "a.txt");
        let c2 = copy_to_dir(&f, &dst_dir).unwrap();
        assert_eq!(c2.file_name().unwrap(), "a (copy).txt");

        let m = move_to_dir(&f, &dst_dir).unwrap();
        assert!(!f.exists());
        assert_eq!(fs::read_to_string(m).unwrap(), "hello");

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn rename_and_copy_never_replace_existing_entries() {
        let dir = env::temp_dir().join(format!("vault_rename_{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let a = dir.join("a");
        let b = dir.join("b");
        fs::write(&a, "one").unwrap();
        fs::write(&b, "two").unwrap();
        assert_eq!(
            rename_new(&a, &b).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        assert!(copy_recursive(&a, &b).is_err());
        assert_eq!(fs::read_to_string(&b).unwrap(), "two");
        fs::remove_file(&b).unwrap();
        std::os::unix::fs::symlink("missing", &b).unwrap();
        assert!(rename_new(&a, &b).is_err());
        assert!(copy_recursive(&a, &b).is_err());
        assert!(b.is_symlink());
        assert!(!dir.join("missing").exists());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn trash_preserves_raw_names_and_handles_collisions() {
        use std::ffi::OsStr;
        let root = env::temp_dir().join(format!("vault_trash_{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let trash = root.join("Trash");
        let src = root.join(OsStr::from_bytes(b"x\xff"));
        fs::write(&src, "original").unwrap();
        let first = trash_into(&src, &trash).unwrap();
        assert_eq!(first.file_name(), src.file_name());
        std::os::unix::fs::symlink("missing", &src).unwrap();
        let second = trash_into(&src, &trash).unwrap();
        assert_eq!(second.file_name().unwrap(), OsStr::from_bytes(b"x\xff.1"));
        assert_eq!(fs::read_link(second).unwrap(), Path::new("missing"));
        assert_eq!(fs::read_to_string(first).unwrap(), "original");
        let info = trash
            .join("info")
            .join(OsStr::from_bytes(b"x\xff.1.trashinfo"));
        assert!(fs::read_to_string(info).unwrap().contains("/x%FF\n"));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn rejects_aliased_descendants_and_preserves_raw_names() {
        use std::os::unix::ffi::OsStrExt;
        let root = env::temp_dir().join(format!("vault_alias_{}", std::process::id()));
        let src = root.join("source");
        let alias = root.join("alias");
        fs::create_dir_all(&src).unwrap();
        std::os::unix::fs::symlink(&src, &alias).unwrap();
        assert_eq!(
            copy_to_dir(&src, &alias).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
        let name = std::ffi::OsStr::from_bytes(b"x\xff.txt");
        fs::write(src.join(name), "hello").unwrap();
        assert_eq!(
            copy_to_dir(&src.join(name), &root).unwrap(),
            root.join(name)
        );
        fs::remove_dir_all(root).unwrap();
    }
}
