mod app;
mod deep_mtime;
mod fs_ops;
mod key;
mod term;

use std::env;
use std::path::PathBuf;
use std::process;

fn resolve_dir(arg: &str) -> PathBuf {
    let path = env::current_dir()
        .unwrap_or_else(|_| PathBuf::from("/"))
        .join(arg);
    let dir = if path.is_file() {
        path.parent().unwrap_or(&path)
    } else {
        &path
    };
    if !dir.is_dir() {
        eprintln!("vault: no such directory '{}'", dir.display());
        process::exit(1);
    }
    dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf())
}

fn main() {
    let mut paths = Vec::new();
    let mut options = true;
    for arg in env::args().skip(1) {
        match arg.as_str() {
            "--" if options => options = false,
            "-v" | "--version" if options => {
                println!("vault {}", env!("CARGO_PKG_VERSION"));
                return;
            }
            "-h" | "--help" if options => {
                println!(
                    "Usage: vault [--] [LEFT_DIR] [RIGHT_DIR]\nTab switch pane    ? help    q quit"
                );
                return;
            }
            flag if options && flag.starts_with('-') && flag != "-" => {
                eprintln!("vault: unknown option '{flag}' (use -- before a path)");
                process::exit(1);
            }
            _ if paths.len() == 2 => {
                eprintln!("vault: expected at most two paths");
                process::exit(1);
            }
            _ => paths.push(arg),
        }
    }
    let left = resolve_dir(paths.first().map_or(".", String::as_str));
    let right = paths
        .get(1)
        .map_or_else(|| left.clone(), |p| resolve_dir(p));

    if let Err(e) = app::run(left, right) {
        eprintln!("vault: {e}");
        process::exit(1);
    }
}
