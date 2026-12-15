mod app;
mod deep_mtime;
mod fs_ops;
mod key;
mod term;

use std::env;
use std::path::PathBuf;
use std::process;

fn resolve_dir(arg: &str) -> PathBuf {
    let p = PathBuf::from(arg);
    let abs = if p.is_absolute() {
        p
    } else {
        env::current_dir().unwrap_or_else(|_| PathBuf::from("/")).join(p)
    };
    if abs.is_dir() {
        abs.canonicalize().unwrap_or(abs)
    } else if let Some(parent) = abs.parent() {
        if parent.is_dir() {
            parent.canonicalize().unwrap_or_else(|_| parent.to_path_buf())
        } else {
            env::current_dir().unwrap_or_else(|_| PathBuf::from("/"))
        }
    } else {
        env::current_dir().unwrap_or_else(|_| PathBuf::from("/"))
    }
}

fn main() {
    let mut args = env::args().skip(1);
    let mut dirs = Vec::new();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-v" | "--version" => {
                println!("vault {}", env!("CARGO_PKG_VERSION"));
                return;
            }
            "-h" | "--help" => {
                println!("Usage: vault [LEFT_DIR] [RIGHT_DIR]");
                println!("Minimalist two-pane TUI file manager with deep-mtime sorting.");
                return;
            }
            _ => dirs.push(resolve_dir(&arg)),
        }
    }

    let cwd = env::current_dir().unwrap_or_else(|_| PathBuf::from("/"));
    let left = dirs.first().cloned().unwrap_or_else(|| cwd.clone());
    let right = dirs.get(1).cloned().unwrap_or_else(|| left.clone());

    if let Err(e) = app::run(left, right) {
        eprintln!("vault: {e}");
        process::exit(1);
    }
}
