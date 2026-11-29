//! Pure-Rust `ls -l` listing built on `std::fs`, for hosts without a GNU `ls`.
//!
//! This module only *produces the raw listing*, in the shape `ls -l` / `ls -la`
//! prints it. Noise-directory filtering, octal permissions, size formatting,
//! the display cap and the recovery hint all stay in `ls.rs`, so a native run is
//! compressed and tracked exactly like a run of the real binary.

use crate::core::runner::NativeOutput;
use anyhow::Result;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// What the (already normalised) `ls` argv asks for.
#[derive(Debug, Clone, Default, PartialEq)]
struct LsConfig {
    /// `-a`: include `.` and `..` and dotfiles
    show_all: bool,
    /// `-t`: newest first
    sort_by_time: bool,
    /// `-S`: largest first
    sort_by_size: bool,
    /// `-r`: reverse the sort order
    reverse: bool,
    /// `-R`: recurse into subdirectories
    recursive: bool,
    /// `-d`: list a directory itself, not its contents
    directory: bool,
    paths: Vec<String>,
}

fn parse_args(args: &[String]) -> LsConfig {
    let mut config = LsConfig::default();
    let mut after_dashdash = false;
    let mut skip_next = false;

    for arg in args {
        if skip_next {
            skip_next = false;
            continue;
        }
        if after_dashdash || !arg.starts_with('-') || arg == "-" {
            config.paths.push(arg.clone());
            continue;
        }
        if arg == "--" {
            after_dashdash = true;
            continue;
        }
        if let Some(long) = arg.strip_prefix("--") {
            let (name, value) = match long.split_once('=') {
                Some((n, v)) => (n, Some(v)),
                None => (long, None),
            };
            match name {
                "all" | "almost-all" => config.show_all = true,
                "reverse" => config.reverse = true,
                "recursive" => config.recursive = true,
                "directory" => config.directory = true,
                "sort" => match value {
                    Some("time") => config.sort_by_time = true,
                    Some("size") => config.sort_by_size = true,
                    _ => {}
                },
                _ => {}
            }
            continue;
        }
        for ch in arg.chars().skip(1) {
            match ch {
                'a' | 'A' => config.show_all = true,
                't' => config.sort_by_time = true,
                'S' => config.sort_by_size = true,
                'r' => config.reverse = true,
                'R' => config.recursive = true,
                'd' => config.directory = true,
                // `-I PATTERN`, `-T COLS`, `-w COLS` take the next argument.
                'I' | 'T' | 'w' => skip_next = true,
                _ => {}
            }
        }
    }

    if config.paths.is_empty() {
        config.paths.push(".".to_string());
    }
    config
}

/// A directory entry with the metadata an `ls -l` line needs.
#[derive(Debug)]
struct LsEntry {
    name: String,
    path: PathBuf,
    is_dir: bool,
    is_symlink: bool,
    readonly: bool,
    size: u64,
    modified: SystemTime,
}

impl LsEntry {
    fn from_path(name: String, path: &Path) -> Result<Self> {
        let metadata = fs::symlink_metadata(path)?;
        let file_type = metadata.file_type();
        // A symlink to a directory reports `is_dir` false on symlink_metadata;
        // that is what `ls -l` shows too (`l` rather than `d`).
        Ok(Self {
            name,
            path: path.to_path_buf(),
            is_dir: file_type.is_dir(),
            is_symlink: file_type.is_symlink(),
            readonly: metadata.permissions().readonly(),
            size: metadata.len(),
            modified: metadata.modified().unwrap_or(SystemTime::UNIX_EPOCH),
        })
    }

    /// Windows has no mode bits, so synthesize the two facts a reader acts on:
    /// whether it is writable, and whether it counts as executable.
    fn mode_string(&self) -> String {
        let kind = if self.is_symlink {
            'l'
        } else if self.is_dir {
            'd'
        } else {
            '-'
        };
        let exec = self.is_dir || is_executable_name(&self.name);
        let w = if self.readonly { '-' } else { 'w' };
        let x = if exec { 'x' } else { '-' };
        let mut out = String::with_capacity(10);
        out.push(kind);
        for who in 0..3 {
            out.push('r');
            // Group and other never get write, as with a 0755/0644 file.
            out.push(if who == 0 { w } else { '-' });
            out.push(x);
        }
        out
    }

    fn line(&self) -> String {
        let when = chrono::DateTime::<chrono::Local>::from(self.modified)
            .format("%b %d %H:%M")
            .to_string();
        format!(
            "{} 1 user group {:>10} {} {}",
            self.mode_string(),
            self.size,
            when,
            self.name
        )
    }
}

/// Windows marks a file executable by extension, not by a mode bit.
fn is_executable_name(name: &str) -> bool {
    let Some((_, ext)) = name.rsplit_once('.') else {
        return false;
    };
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "exe" | "bat" | "cmd" | "com" | "ps1"
    )
}

fn sort_entries(entries: &mut [LsEntry], config: &LsConfig) {
    entries.sort_by(|a, b| {
        let ord = if config.sort_by_time {
            b.modified.cmp(&a.modified).then_with(|| a.name.cmp(&b.name))
        } else if config.sort_by_size {
            b.size.cmp(&a.size).then_with(|| a.name.cmp(&b.name))
        } else {
            a.name.cmp(&b.name)
        };
        if config.reverse { ord.reverse() } else { ord }
    });
}

/// The entries of one directory, `.` and `..` first when `-a` is set.
fn read_dir_entries(dir: &Path, config: &LsConfig) -> Result<Vec<LsEntry>> {
    let mut entries = Vec::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if let Ok(e) = LsEntry::from_path(name, &entry.path()) {
            entries.push(e);
        }
    }
    sort_entries(&mut entries, config);

    if config.show_all {
        let mut dots = Vec::new();
        if let Ok(e) = LsEntry::from_path(".".to_string(), dir) {
            dots.push(e);
        }
        if let Ok(e) = LsEntry::from_path("..".to_string(), &dir.join("..")) {
            dots.push(e);
        }
        dots.extend(entries);
        return Ok(dots);
    }
    Ok(entries)
}

fn list_dir(dir: &Path, header: Option<&str>, config: &LsConfig, out: &mut String) -> Result<()> {
    let entries = read_dir_entries(dir, config)?;

    if let Some(header) = header {
        out.push_str(header);
        out.push_str(":\n");
    }
    out.push_str(&format!("total {}\n", entries.len()));
    for entry in &entries {
        out.push_str(&entry.line());
        out.push('\n');
    }

    if config.recursive {
        for entry in &entries {
            if entry.is_dir && entry.name != "." && entry.name != ".." {
                out.push('\n');
                let shown = entry.path.to_string_lossy();
                list_dir(&entry.path, Some(&shown), config, out)?;
            }
        }
    }
    Ok(())
}

/// Produce what `ls -l[a] ARGS` would print.
///
/// `args` is the argv the real `ls` would have received (see `ls::plan`), so the
/// flags rtk itself prepends, and a `--` before the operands, are understood.
/// Missing operands go to stderr with exit 2, like `ls`.
pub fn native_ls(args: &[String], verbose: u8) -> Result<NativeOutput> {
    let config = parse_args(args);
    let mut stdout = String::new();
    let mut stderr = String::new();
    let mut exit_code = 0;
    let many = config.paths.len() > 1;

    // Like `ls`, report missing operands first, list non-directory operands
    // together with no header, then each directory under its own `DIR:` header.
    let mut files: Vec<(&String, PathBuf)> = Vec::new();
    let mut dirs: Vec<(&String, PathBuf)> = Vec::new();
    for path_str in &config.paths {
        let path = PathBuf::from(path_str);
        match fs::metadata(&path) {
            Ok(m) if m.is_dir() && !config.directory => dirs.push((path_str, path)),
            Ok(_) => files.push((path_str, path)),
            Err(_) => {
                stderr.push_str(&format!(
                    "ls: cannot access '{}': No such file or directory\n",
                    path_str
                ));
                exit_code = 2;
            }
        }
    }

    for (path_str, path) in &files {
        if let Ok(entry) = LsEntry::from_path((*path_str).clone(), path) {
            stdout.push_str(&entry.line());
            stdout.push('\n');
        }
    }

    for (path_str, path) in &dirs {
        let header = (many || config.recursive).then_some(path_str.as_str());
        let mut block = String::new();
        match list_dir(path, header, &config, &mut block) {
            Ok(()) => {
                if !stdout.is_empty() {
                    stdout.push('\n');
                }
                stdout.push_str(&block);
            }
            Err(e) => {
                stderr.push_str(&format!(
                    "ls: cannot open directory '{}': {}\n",
                    path_str, e
                ));
                exit_code = 2;
            }
        }
    }

    if verbose > 0 {
        eprintln!("Native ls for: {:?}", config.paths);
    }

    Ok(NativeOutput {
        stdout,
        stderr,
        exit_code,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn test_parse_args_flags_and_paths() {
        let config = parse_args(&args(&["-la", "-t", "-r", "--", "src", "-weird"]));
        assert!(config.show_all && config.sort_by_time && config.reverse);
        assert_eq!(config.paths, vec!["src", "-weird"]);
    }

    #[test]
    fn test_parse_args_defaults_to_cwd() {
        assert_eq!(parse_args(&args(&["-l", "--"])).paths, vec!["."]);
    }

    #[test]
    fn test_parse_args_value_flag_skips_operand() {
        let config = parse_args(&args(&["-l", "-I", "*.o", "--", "dir"]));
        assert_eq!(config.paths, vec!["dir"]);
    }

    #[test]
    fn test_mode_string() {
        let temp = tempdir().unwrap();
        fs::write(temp.path().join("a.exe"), "x").unwrap();
        fs::write(temp.path().join("b.txt"), "x").unwrap();
        fs::create_dir(temp.path().join("d")).unwrap();
        let exe = LsEntry::from_path("a.exe".into(), &temp.path().join("a.exe")).unwrap();
        let txt = LsEntry::from_path("b.txt".into(), &temp.path().join("b.txt")).unwrap();
        let dir = LsEntry::from_path("d".into(), &temp.path().join("d")).unwrap();
        assert_eq!(exe.mode_string(), "-rwxr-xr-x");
        assert_eq!(txt.mode_string(), "-rw-r--r--");
        assert_eq!(dir.mode_string(), "drwxr-xr-x");
    }

    #[test]
    fn test_listing_shape_is_ls_l() {
        let temp = tempdir().unwrap();
        fs::write(temp.path().join("b.txt"), "hello").unwrap();
        fs::create_dir(temp.path().join("src")).unwrap();
        let root = temp.path().to_string_lossy().into_owned();

        let out = native_ls(&args(&["-l", "--", &root]), 0).unwrap();
        assert_eq!(out.exit_code, 0);
        let lines: Vec<&str> = out.stdout.lines().collect();
        assert_eq!(lines[0], "total 2");
        assert!(lines[1].starts_with("-rw-r--r-- 1 user group"), "{lines:?}");
        assert!(lines[1].ends_with(" b.txt"), "{lines:?}");
        assert!(lines[2].starts_with("drwxr-xr-x"), "{lines:?}");
        assert!(lines[2].ends_with(" src"), "{lines:?}");
    }

    #[test]
    fn test_show_all_lists_dot_entries() {
        let temp = tempdir().unwrap();
        fs::write(temp.path().join("a.txt"), "x").unwrap();
        let root = temp.path().to_string_lossy().into_owned();

        let out = native_ls(&args(&["-la", "--", &root]), 0).unwrap();
        let names: Vec<&str> = out
            .stdout
            .lines()
            .skip(1)
            .map(|l| l.rsplit(' ').next().unwrap())
            .collect();
        assert_eq!(names, vec![".", "..", "a.txt"]);
    }

    #[test]
    fn test_noise_dirs_are_left_for_the_filter() {
        // Filtering is ls.rs's job, so the raw listing keeps node_modules.
        let temp = tempdir().unwrap();
        fs::create_dir(temp.path().join("node_modules")).unwrap();
        let root = temp.path().to_string_lossy().into_owned();
        let out = native_ls(&args(&["-l", "--", &root]), 0).unwrap();
        assert!(out.stdout.contains("node_modules"));
    }

    #[test]
    fn test_sort_by_time_newest_first_and_reverse() {
        let temp = tempdir().unwrap();
        fs::write(temp.path().join("a.txt"), "first").unwrap();
        let later = std::time::SystemTime::now() + std::time::Duration::from_secs(60);
        let b = fs::File::create(temp.path().join("b.txt")).unwrap();
        b.set_modified(later).unwrap();
        drop(b);
        let config = LsConfig {
            sort_by_time: true,
            ..Default::default()
        };
        let entries = read_dir_entries(temp.path(), &config).unwrap();
        assert_eq!(entries[0].name, "b.txt");

        let config = LsConfig {
            sort_by_time: true,
            reverse: true,
            ..Default::default()
        };
        let entries = read_dir_entries(temp.path(), &config).unwrap();
        assert_eq!(entries[0].name, "a.txt");
    }

    #[test]
    fn test_missing_path_is_exit_2() {
        let temp = tempdir().unwrap();
        let missing = temp.path().join("nope").to_string_lossy().into_owned();
        let out = native_ls(&args(&["-l", "--", &missing]), 0).unwrap();
        assert_eq!(out.exit_code, 2);
        assert!(out.stderr.contains("cannot access"));
        assert!(out.stdout.is_empty());
    }

    #[test]
    fn test_recursive_headers() {
        let temp = tempdir().unwrap();
        fs::create_dir(temp.path().join("sub")).unwrap();
        fs::write(temp.path().join("sub/x.txt"), "x").unwrap();
        let root = temp.path().to_string_lossy().into_owned();
        let out = native_ls(&args(&["-lR", "--", &root]), 0).unwrap();
        assert!(out.stdout.contains(&format!("{}:", root)));
        assert!(out.stdout.contains("x.txt"));
    }
}
