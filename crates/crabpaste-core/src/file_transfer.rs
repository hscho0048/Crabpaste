//! Reading dragged files and folders, and writing received ones safely.
//!
//! Wire paths are relative and '/'-separated. The first component is an item
//! the user dragged; everything below it keeps its structure.

use crate::types::FileTransferFile;
use anyhow::{anyhow, bail, Context, Result};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// With its header, one chunk still fits into a single encrypted frame.
pub const FILE_CHUNK_BYTES: usize = 60 * 1024;
pub const MAX_TRANSFER_FILES: usize = 5_000;
pub const MAX_TRANSFER_BYTES: u64 = 20 * 1024 * 1024 * 1024;
const MAX_PATH_DEPTH: usize = 64;

#[derive(Debug, Clone)]
pub struct OutboundFile {
    pub source_path: PathBuf,
    pub relative_path: String,
    pub size: u64,
}

/// Everything one drag carries, with folders expanded.
#[derive(Debug, Clone, Default)]
pub struct OutboundSet {
    pub files: Vec<OutboundFile>,
    pub empty_directories: Vec<String>,
}

impl OutboundSet {
    pub fn is_empty(&self) -> bool {
        self.files.is_empty() && self.empty_directories.is_empty()
    }

    pub fn total_bytes(&self) -> u64 {
        self.files.iter().map(|file| file.size).sum()
    }

    fn check_limits(&self) -> Result<()> {
        if self.files.len() + self.empty_directories.len() > MAX_TRANSFER_FILES {
            bail!("too many files (limit {MAX_TRANSFER_FILES})");
        }
        if self.total_bytes() > MAX_TRANSFER_BYTES {
            bail!("too large (limit {} GB)", MAX_TRANSFER_BYTES >> 30);
        }
        Ok(())
    }

    fn add_directory(&mut self, directory: &Path, wire_path: &str, depth: usize) -> Result<()> {
        if depth > MAX_PATH_DEPTH {
            bail!("folders are nested too deeply");
        }
        let mut entries = fs::read_dir(directory)
            .and_then(Iterator::collect::<std::io::Result<Vec<_>>>)
            .with_context(|| format!("failed to read {}", directory.display()))?;
        entries.sort_by_key(fs::DirEntry::file_name);
        let mut used = HashSet::new();
        let mut empty = true;
        for entry in entries {
            // Links are skipped: they could lead back up or out of the folder.
            let metadata = entry
                .metadata()
                .with_context(|| format!("failed to read {}", entry.path().display()))?;
            let name = entry.file_name();
            let Some(name) = name.to_str().filter(|_| !metadata.is_symlink()) else {
                continue;
            };
            let name = unique_name(&sanitize_file_name(name), &mut used, |_| false);
            let wire_path = format!("{wire_path}/{name}");
            empty = false;
            if metadata.is_dir() {
                self.add_directory(&entry.path(), &wire_path, depth + 1)?;
            } else {
                self.files.push(OutboundFile {
                    source_path: entry.path(),
                    relative_path: wire_path,
                    size: metadata.len(),
                });
            }
            self.check_limits()?;
        }
        if empty {
            self.empty_directories.push(wire_path.to_string());
        }
        Ok(())
    }
}

pub fn build_outbound_set(paths: &[PathBuf]) -> Result<OutboundSet> {
    let mut set = OutboundSet::default();
    let mut used = HashSet::new();
    for path in paths {
        let Ok(metadata) = fs::metadata(path) else {
            continue;
        };
        let name = display_name(path);
        let name = unique_name(&sanitize_file_name(&name), &mut used, |_| false);
        if metadata.is_dir() {
            set.add_directory(path, &name, 1)?;
        } else {
            set.files.push(OutboundFile {
                source_path: path.clone(),
                relative_path: name,
                size: metadata.len(),
            });
        }
        set.check_limits()?;
    }
    Ok(set)
}

pub fn display_name(path: &Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}

#[derive(Debug)]
pub struct IncomingFile {
    temp_path: PathBuf,
    expected_size: u64,
    received_size: u64,
}

/// A transfer being received. Everything is written below one hidden folder
/// inside the destination and only moved into place once complete, so a
/// broken transfer never leaves half a file behind.
#[derive(Debug)]
pub struct IncomingTransfer {
    pub destination_dir: PathBuf,
    pub total_bytes: u64,
    pub received_bytes: u64,
    temp_dir: PathBuf,
    /// Sanitized names of the dragged items, in the order they arrived.
    roots: Vec<String>,
    files: HashMap<String, IncomingFile>,
    empty_directories: Vec<PathBuf>,
    /// Chunks of one file arrive together, so one open handle is enough.
    open_file: Option<(String, File)>,
}

impl IncomingTransfer {
    pub fn prepare(
        transfer_id: &str,
        destination_dir: PathBuf,
        files: &[FileTransferFile],
        empty_directories: &[String],
    ) -> Result<Self> {
        if files.is_empty() && empty_directories.is_empty() {
            bail!("file transfer contains no files");
        }
        if files.len() + empty_directories.len() > MAX_TRANSFER_FILES {
            bail!("file transfer contains too many files");
        }
        let mut names = WireNames::default();
        let mut total_bytes = 0_u64;
        let mut planned = HashMap::new();
        for file in files {
            total_bytes = total_bytes
                .checked_add(file.size)
                .filter(|total| *total <= MAX_TRANSFER_BYTES)
                .ok_or_else(|| anyhow!("file transfer exceeds the maximum size"))?;
            let path = names.local_path(&file.relative_path)?;
            if planned
                .insert(file.relative_path.clone(), (path, file.size))
                .is_some()
            {
                bail!("duplicate file transfer path");
            }
        }
        let empty_directories = empty_directories
            .iter()
            .map(|path| names.local_path(path))
            .collect::<Result<Vec<_>>>()?;

        fs::create_dir_all(&destination_dir).with_context(|| {
            format!(
                "failed to create transfer destination {}",
                destination_dir.display()
            )
        })?;
        let temp_dir = destination_dir.join(format!(
            ".crabpaste-{}-{}",
            sanitize_file_name(transfer_id),
            uuid::Uuid::new_v4().simple()
        ));
        fs::create_dir(&temp_dir)
            .with_context(|| format!("failed to create {}", temp_dir.display()))?;
        hide(&temp_dir);

        Ok(Self {
            destination_dir,
            total_bytes,
            received_bytes: 0,
            files: planned
                .into_iter()
                .map(|(wire_path, (path, size))| {
                    let file = IncomingFile {
                        temp_path: temp_dir.join(path),
                        expected_size: size,
                        received_size: 0,
                    };
                    (wire_path, file)
                })
                .collect(),
            empty_directories: empty_directories
                .into_iter()
                .map(|path| temp_dir.join(path))
                .collect(),
            roots: names.roots,
            temp_dir,
            open_file: None,
        })
    }

    pub fn append_chunk(&mut self, wire_path: &str, offset: u64, data: &[u8]) -> Result<()> {
        if data.len() > FILE_CHUNK_BYTES {
            bail!("file chunk exceeds the maximum chunk size");
        }
        let file = self
            .files
            .get_mut(wire_path)
            .ok_or_else(|| anyhow!("file transfer chunk references an unknown file"))?;
        if offset != file.received_size {
            bail!(
                "unexpected file chunk offset: expected {}, got {offset}",
                file.received_size
            );
        }
        if file.received_size + data.len() as u64 > file.expected_size {
            bail!("file chunk exceeds expected transfer size");
        }
        if self
            .open_file
            .as_ref()
            .is_none_or(|(open, _)| open != wire_path)
        {
            self.open_file = None;
            self.open_file = Some((
                wire_path.to_string(),
                open_temp_file(&file.temp_path, offset > 0)?,
            ));
        }
        if let Some((_, output)) = &mut self.open_file {
            output
                .write_all(data)
                .with_context(|| format!("failed to write {}", file.temp_path.display()))?;
        }
        file.received_size += data.len() as u64;
        self.received_bytes += data.len() as u64;
        Ok(())
    }

    /// Moves the finished items into the destination and returns their paths.
    pub fn finish(mut self) -> Result<Vec<PathBuf>> {
        self.open_file = None;
        for file in self.files.values() {
            if file.received_size != file.expected_size {
                bail!(
                    "incomplete file transfer: expected {} bytes, got {} bytes",
                    file.expected_size,
                    file.received_size
                );
            }
            if file.expected_size == 0 {
                open_temp_file(&file.temp_path, false)?;
            }
        }
        for directory in &self.empty_directories {
            fs::create_dir_all(directory)
                .with_context(|| format!("failed to create {}", directory.display()))?;
        }

        // Two transfers ending together must not pick the same free name.
        static PLACING: Mutex<()> = Mutex::new(());
        let _placing = PLACING.lock().unwrap_or_else(|err| err.into_inner());
        let mut saved: Vec<PathBuf> = Vec::new();
        for root in &self.roots {
            // Chosen only now: a file may have appeared since the start, and
            // renaming onto it would destroy it.
            let name = unique_name(root, &mut HashSet::new(), |name| {
                fs::symlink_metadata(self.destination_dir.join(name)).is_ok()
            });
            let target = self.destination_dir.join(name);
            if let Err(err) = fs::rename(self.temp_dir.join(root), &target) {
                // Take back what this transfer already placed.
                for path in &saved {
                    let _ = if path.is_dir() {
                        fs::remove_dir_all(path)
                    } else {
                        fs::remove_file(path)
                    };
                }
                return Err(err).with_context(|| format!("failed to save {}", target.display()));
            }
            saved.push(target);
        }
        Ok(saved)
    }
}

impl Drop for IncomingTransfer {
    fn drop(&mut self) {
        self.open_file = None;
        let _ = fs::remove_dir_all(&self.temp_dir);
    }
}

fn open_temp_file(path: &Path, append: bool) -> Result<File> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("failed to create {}", parent.display()))?;
    }
    let mut options = OpenOptions::new();
    if append {
        options.append(true);
    } else {
        options.write(true).create_new(true);
    }
    options
        .open(path)
        .with_context(|| format!("failed to create {}", path.display()))
}

/// Maps wire paths to safe local ones, keeping names unique where this
/// machine's rules make two of them collide.
#[derive(Default)]
struct WireNames {
    roots: Vec<String>,
    /// Wire directory -> (wire name -> local name, local names in use).
    directories: BTreeMap<String, (HashMap<String, String>, HashSet<String>)>,
}

impl WireNames {
    fn local_path(&mut self, wire_path: &str) -> Result<PathBuf> {
        if wire_path.contains('\\') || wire_path.split('/').count() > MAX_PATH_DEPTH {
            bail!("invalid transfer file name");
        }
        let mut local = PathBuf::new();
        let mut wire_directory = String::new();
        for component in wire_path.split('/') {
            if matches!(component.trim(), "" | "." | "..") || is_drive_prefix(component) {
                bail!("invalid transfer file name");
            }
            let (names, used) = self.directories.entry(wire_directory.clone()).or_default();
            let name = match names.get(component) {
                Some(name) => name.clone(),
                None => {
                    let name = unique_name(&sanitize_file_name(component), used, |_| false);
                    names.insert(component.to_string(), name.clone());
                    if wire_directory.is_empty() {
                        self.roots.push(name.clone());
                    }
                    name
                }
            };
            local.push(name);
            wire_directory.push('/');
            wire_directory.push_str(component);
        }
        Ok(local)
    }
}

fn is_drive_prefix(component: &str) -> bool {
    let bytes = component.as_bytes();
    bytes.len() == 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}

fn sanitize_file_name(input: &str) -> String {
    const FORBIDDEN: [char; 9] = ['<', '>', ':', '"', '/', '\\', '|', '?', '*'];
    let name = input
        .chars()
        .map(|ch| {
            if ch.is_control() || FORBIDDEN.contains(&ch) {
                '_'
            } else {
                ch
            }
        })
        .collect::<String>();
    // Windows drops trailing dots and spaces, which would alias other names.
    let name = name.trim_end_matches(['.', ' ']).trim_start();
    if name.is_empty() {
        "file".to_string()
    } else if is_reserved_device_name(name) {
        format!("_{name}")
    } else {
        name.to_string()
    }
}

fn is_reserved_device_name(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or(name).trim_end();
    let stem = stem.to_ascii_uppercase();
    matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || stem
            .strip_prefix("COM")
            .or_else(|| stem.strip_prefix("LPT"))
            .is_some_and(|rest| rest.len() == 1 && rest.as_bytes()[0].is_ascii_digit())
}

fn dedupe_key(name: &str) -> String {
    if cfg!(windows) {
        name.to_lowercase()
    } else {
        name.to_string()
    }
}

fn unique_name(base: &str, used: &mut HashSet<String>, is_taken: impl Fn(&str) -> bool) -> String {
    let path = Path::new(base);
    let stem = path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or(base);
    let extension = path
        .extension()
        .and_then(|extension| extension.to_str())
        .map(|extension| format!(".{extension}"))
        .unwrap_or_default();
    let mut candidate = base.to_string();
    let mut index = 2_u32;
    while used.contains(&dedupe_key(&candidate)) || is_taken(&candidate) {
        candidate = format!("{stem} ({index}){extension}");
        index += 1;
    }
    used.insert(dedupe_key(&candidate));
    candidate
}

#[cfg(windows)]
fn hide(path: &Path) {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{SetFileAttributesW, FILE_ATTRIBUTE_HIDDEN};
    let wide = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect::<Vec<_>>();
    unsafe {
        let _ = SetFileAttributesW(wide.as_ptr(), FILE_ATTRIBUTE_HIDDEN);
    }
}

#[cfg(not(windows))]
fn hide(_path: &Path) {}

pub fn read_file_chunk(file: &mut File, buffer: &mut [u8]) -> Result<usize> {
    use std::io::Read;
    // Fill the buffer: short reads would turn into many tiny chunks.
    let mut filled = 0;
    while filled < buffer.len() {
        match file.read(&mut buffer[filled..]) {
            Ok(0) => break,
            Ok(read) => filled += read,
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => {}
            Err(err) => return Err(err).context("failed to read file chunk"),
        }
    }
    Ok(filled)
}

pub fn fallback_download_dir() -> PathBuf {
    directories::UserDirs::new()
        .and_then(|dirs| dirs.download_dir().map(Path::to_path_buf))
        .unwrap_or_else(std::env::temp_dir)
        .join("Crabpaste")
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TempTestDir(PathBuf);

    impl TempTestDir {
        fn new(name: &str) -> Self {
            let path =
                std::env::temp_dir().join(format!("crabpaste-{name}-{}", uuid::Uuid::new_v4()));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl std::ops::Deref for TempTestDir {
        type Target = PathBuf;

        fn deref(&self) -> &Self::Target {
            &self.0
        }
    }

    impl Drop for TempTestDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn file(path: &str, size: u64) -> FileTransferFile {
        FileTransferFile {
            relative_path: path.to_string(),
            size,
        }
    }

    fn prepare(dir: &Path, files: &[FileTransferFile]) -> Result<IncomingTransfer> {
        IncomingTransfer::prepare("id", dir.to_path_buf(), files, &[])
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut names = fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect::<Vec<_>>();
        names.sort();
        names
    }

    #[test]
    fn hostile_paths_never_leave_the_destination() {
        let dir = TempTestDir::new("hostile");
        for path in [
            "../secret.txt",
            "a/../../secret.txt",
            "/etc/passwd",
            "C:/secret.txt",
            "C:\\secret.txt",
            "a\\..\\b",
            "a//b",
            "",
            ".",
            " .. /x",
        ] {
            assert!(prepare(&dir, &[file(path, 1)]).is_err(), "{path:?}");
        }
        assert!(names(&dir).is_empty());
    }

    #[test]
    fn folder_tree_survives_a_round_trip() {
        let source = TempTestDir::new("tree-source");
        let root = source.join("Project");
        fs::create_dir_all(root.join("src/deep")).unwrap();
        fs::create_dir_all(root.join("empty")).unwrap();
        fs::write(root.join("readme.md"), b"hello").unwrap();
        fs::write(root.join("src/deep/main.rs"), vec![7_u8; 100_000]).unwrap();
        fs::write(root.join("src/zero"), b"").unwrap();
        fs::write(source.join("single.txt"), b"one").unwrap();

        let set = build_outbound_set(&[root, source.join("single.txt")]).unwrap();
        let target = TempTestDir::new("tree-target");
        let wire = set
            .files
            .iter()
            .map(|item| file(&item.relative_path, item.size))
            .collect::<Vec<_>>();
        let mut incoming =
            IncomingTransfer::prepare("id", target.to_path_buf(), &wire, &set.empty_directories)
                .unwrap();
        for item in &set.files {
            let mut input = File::open(&item.source_path).unwrap();
            let mut buffer = vec![0; FILE_CHUNK_BYTES];
            let mut offset = 0;
            loop {
                let read = read_file_chunk(&mut input, &mut buffer).unwrap();
                if read == 0 {
                    break;
                }
                incoming
                    .append_chunk(&item.relative_path, offset, &buffer[..read])
                    .unwrap();
                offset += read as u64;
            }
        }
        assert_eq!(incoming.received_bytes, incoming.total_bytes);
        let saved = incoming.finish().unwrap();

        assert_eq!(saved.len(), 2);
        assert_eq!(names(&target), ["Project", "single.txt"]);
        assert_eq!(
            names(&target.join("Project")),
            ["empty", "readme.md", "src"]
        );
        assert_eq!(
            fs::read(target.join("Project/src/deep/main.rs")).unwrap(),
            vec![7_u8; 100_000]
        );
        assert_eq!(fs::read(target.join("Project/src/zero")).unwrap(), b"");
    }

    #[test]
    fn colliding_names_are_kept_apart() {
        let dir = TempTestDir::new("dedupe");
        let transfer = prepare(&dir, &[file("report:txt", 0), file("report?txt", 0)]).unwrap();
        transfer.finish().unwrap();
        assert_eq!(names(&dir), ["report_txt", "report_txt (2)"]);
    }

    #[test]
    fn existing_files_are_never_overwritten() {
        let dir = TempTestDir::new("existing");
        fs::write(dir.join("a (2).txt"), b"2").unwrap();
        let mut transfer = prepare(&dir, &[file("a.txt", 1)]).unwrap();
        transfer.append_chunk("a.txt", 0, b"x").unwrap();
        // Appears while the transfer is running.
        fs::write(dir.join("a.txt"), b"1").unwrap();
        let saved = transfer.finish().unwrap();
        assert_eq!(saved, [dir.join("a (3).txt")]);
        assert_eq!(fs::read(dir.join("a.txt")).unwrap(), b"1");
    }

    #[test]
    fn overlapping_transfers_with_the_same_name_keep_both_files() {
        let dir = TempTestDir::new("overlap");
        let started = [b"1", b"2"].map(|data| {
            let mut transfer = prepare(&dir, &[file("a.txt", 1)]).unwrap();
            transfer.append_chunk("a.txt", 0, data).unwrap();
            transfer
        });
        let threads = started.map(|transfer| std::thread::spawn(|| transfer.finish().unwrap()));
        for thread in threads {
            thread.join().unwrap();
        }
        assert_eq!(names(&dir), ["a (2).txt", "a.txt"]);
    }

    #[test]
    fn duplicate_wire_paths_and_absurd_sizes_are_rejected() {
        let dir = TempTestDir::new("limits");
        assert!(prepare(&dir, &[file("a", 1), file("a", 2)]).is_err());
        assert!(prepare(&dir, &[file("huge", u64::MAX)]).is_err());
        assert!(prepare(&dir, &[]).is_err());
        assert!(names(&dir).is_empty());
    }

    #[test]
    fn oversized_or_misplaced_chunks_are_rejected() {
        let dir = TempTestDir::new("chunks");
        let mut transfer = prepare(&dir, &[file("a", FILE_CHUNK_BYTES as u64 * 4)]).unwrap();
        let oversized = vec![0_u8; FILE_CHUNK_BYTES + 1];
        assert!(transfer.append_chunk("a", 0, &oversized).is_err());
        assert!(transfer.append_chunk("a", 5, b"x").is_err());
        assert!(transfer.append_chunk("other", 0, b"x").is_err());
        transfer
            .append_chunk("a", 0, &oversized[..FILE_CHUNK_BYTES])
            .unwrap();
        assert_eq!(transfer.received_bytes, FILE_CHUNK_BYTES as u64);
    }

    #[test]
    fn unfinished_transfer_leaves_nothing_behind() {
        let dir = TempTestDir::new("unfinished");
        let mut transfer = prepare(&dir, &[file("a", 2), file("b", 1)]).unwrap();
        transfer.append_chunk("a", 0, b"x").unwrap();
        assert_eq!(names(&dir).len(), 1);
        assert!(transfer.finish().is_err());
        assert!(names(&dir).is_empty());
    }

    #[test]
    fn reserved_and_trailing_names_are_defused() {
        assert_eq!(sanitize_file_name("CON.txt"), "_CON.txt");
        assert_eq!(sanitize_file_name("com1"), "_com1");
        assert_eq!(sanitize_file_name("a.txt. . "), "a.txt");
        assert_eq!(sanitize_file_name(".gitignore"), ".gitignore");
        assert_eq!(sanitize_file_name("..."), "file");
        assert_eq!(sanitize_file_name("computer"), "computer");
    }
}
