use anyhow::{anyhow, Context, Result};
use std::collections::{HashMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Component, Path, PathBuf};

#[derive(Debug)]
pub struct IncomingFile {
    pub final_path: PathBuf,
    pub temp_path: PathBuf,
    pub file: Option<File>,
    pub expected_size: u64,
    pub received_size: u64,
}

#[derive(Debug, Default)]
pub struct IncomingTransfer {
    pub source_peer_id: String,
    pub destination_dir: PathBuf,
    pub files: HashMap<String, IncomingFile>,
}

#[derive(Debug, Clone)]
pub struct OutboundFile {
    pub source_path: PathBuf,
    pub relative_path: String,
    pub size: u64,
}

pub const FILE_CHUNK_BYTES: usize = 64 * 1024;
/// Longest base64 payload a valid chunk can carry (4 output bytes per 3 input).
pub const MAX_ENCODED_CHUNK_LEN: usize = FILE_CHUNK_BYTES.div_ceil(3) * 4;
pub const MAX_TRANSFER_FILES: usize = 64;
pub const MAX_TRANSFER_BYTES: u64 = 512 * 1024 * 1024;

#[derive(Default)]
struct TransferQuota {
    count: usize,
    total_bytes: u64,
}

impl TransferQuota {
    fn add(&mut self, size: u64) -> Result<()> {
        if self.count >= MAX_TRANSFER_FILES {
            return Err(anyhow!("file transfer contains too many files"));
        }
        self.total_bytes = self
            .total_bytes
            .checked_add(size)
            .ok_or_else(|| anyhow!("file transfer size overflow"))?;
        if self.total_bytes > MAX_TRANSFER_BYTES {
            return Err(anyhow!("file transfer exceeds the maximum size"));
        }
        self.count += 1;
        Ok(())
    }
}

pub fn build_outbound_files(paths: Vec<PathBuf>) -> Result<Vec<OutboundFile>> {
    let mut used = HashSet::new();
    let mut files = Vec::new();
    let mut quota = TransferQuota::default();
    for path in paths {
        let metadata = match fs::metadata(&path) {
            Ok(metadata) if metadata.is_file() => metadata,
            _ => continue,
        };
        let Some(file_name) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        quota.add(metadata.len())?;
        let relative_path = unique_file_name(&sanitize_file_name(file_name), &mut used);
        files.push(OutboundFile {
            source_path: path,
            relative_path,
            size: metadata.len(),
        });
    }
    Ok(files)
}

pub fn prepare_incoming_transfer(
    source_peer_id: String,
    transfer_id: &str,
    destination_dir: PathBuf,
    files: &[crate::types::FileTransferFile],
) -> Result<IncomingTransfer> {
    if files.is_empty() {
        return Err(anyhow!("file transfer contains no files"));
    }

    let mut seen_wire_paths = HashSet::new();
    let mut quota = TransferQuota::default();
    let mut planned = Vec::new();
    for file in files {
        if !seen_wire_paths.insert(file.relative_path.clone()) {
            return Err(anyhow!("duplicate file transfer path"));
        }
        quota.add(file.size)?;
        planned.push((
            file.relative_path.clone(),
            safe_relative_file_name(&file.relative_path)?,
            file.size,
        ));
    }

    fs::create_dir_all(&destination_dir).with_context(|| {
        format!(
            "failed to create transfer destination {}",
            destination_dir.display()
        )
    })?;

    let safe_transfer_id = sanitize_file_name(transfer_id);
    let mut used = HashSet::new();
    let mut incoming = HashMap::new();
    let mut created_temp_paths = Vec::new();
    for (wire_path, safe_name, size) in planned {
        let final_path = unique_destination_path(&destination_dir, &safe_name, &mut used);
        let temp_path = destination_dir.join(format!(
            ".crabpaste-{safe_transfer_id}-{}.part",
            uuid::Uuid::new_v4()
        ));
        let file = match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp_path)
        {
            Ok(file) => file,
            Err(err) => {
                drop(incoming);
                cleanup_temp_paths(&created_temp_paths);
                return Err(err)
                    .with_context(|| format!("failed to create {}", temp_path.display()));
            }
        };
        created_temp_paths.push(temp_path.clone());
        incoming.insert(
            wire_path,
            IncomingFile {
                final_path,
                temp_path,
                file: Some(file),
                expected_size: size,
                received_size: 0,
            },
        );
    }

    Ok(IncomingTransfer {
        source_peer_id,
        destination_dir,
        files: incoming,
    })
}

pub fn append_chunk(file: &mut IncomingFile, offset: u64, data: &[u8]) -> Result<()> {
    if data.len() > FILE_CHUNK_BYTES {
        return Err(anyhow!("file chunk exceeds the maximum chunk size"));
    }
    if offset != file.received_size {
        return Err(anyhow!(
            "unexpected file chunk offset: expected {}, got {}",
            file.received_size,
            offset
        ));
    }
    if file.received_size.saturating_add(data.len() as u64) > file.expected_size {
        return Err(anyhow!("file chunk exceeds expected transfer size"));
    }

    let output = file
        .file
        .as_mut()
        .ok_or_else(|| anyhow!("transfer file handle is already closed"))?;
    output
        .write_all(data)
        .with_context(|| format!("failed to write {}", file.temp_path.display()))?;
    file.received_size += data.len() as u64;
    Ok(())
}

pub fn finish_transfer(transfer: IncomingTransfer) -> Result<Vec<PathBuf>> {
    let mut files = transfer.files.into_values().collect::<Vec<_>>();
    // Deterministic commit order so a mid-transfer failure rolls back the
    // same set of files every time.
    files.sort_by(|a, b| a.final_path.cmp(&b.final_path));
    for file in &mut files {
        // Close the open handle before checking metadata / renaming on Windows.
        if let Some(mut handle) = file.file.take() {
            let _ = handle.flush();
        }
    }
    let temp_paths = files
        .iter()
        .map(|file| file.temp_path.clone())
        .collect::<Vec<_>>();
    for file in &files {
        if file.received_size != file.expected_size {
            cleanup_temp_paths(&temp_paths);
            return Err(anyhow!(
                "incomplete file transfer: expected {} bytes, got {} bytes",
                file.expected_size,
                file.received_size
            ));
        }
        let actual_size = match fs::metadata(&file.temp_path) {
            Ok(metadata) => metadata.len(),
            Err(err) => {
                cleanup_temp_paths(&temp_paths);
                return Err(err)
                    .with_context(|| format!("failed to inspect {}", file.temp_path.display()));
            }
        };
        if actual_size != file.expected_size {
            cleanup_temp_paths(&temp_paths);
            return Err(anyhow!(
                "file transfer temp size mismatch: expected {} bytes, got {} bytes",
                file.expected_size,
                actual_size
            ));
        }
    }

    let mut saved: Vec<PathBuf> = Vec::new();
    for file in &files {
        match commit_final_file(file) {
            Ok(final_path) => saved.push(final_path),
            Err(err) => {
                // A partially committed transfer must not leave earlier files
                // behind: roll back what was already moved, then drop the temps.
                cleanup_temp_paths(&saved);
                cleanup_temp_paths(&temp_paths);
                return Err(err);
            }
        }
    }
    Ok(saved)
}

/// Moves a finished temp file into place and returns where it landed.
fn commit_final_file(file: &IncomingFile) -> Result<PathBuf> {
    let final_path = reserve_final_path(&file.final_path)?;
    if let Err(err) = fs::rename(&file.temp_path, &final_path) {
        let _ = fs::remove_file(&final_path);
        return Err(err).with_context(|| {
            format!(
                "failed to move {} to {}",
                file.temp_path.display(),
                final_path.display()
            )
        });
    }
    Ok(final_path)
}

/// Claims a free name with an empty placeholder. The name planned when the
/// transfer started may have been taken since (another transfer, the user),
/// and `rename` silently replaces an existing file.
fn reserve_final_path(planned: &Path) -> Result<PathBuf> {
    let parent = planned
        .parent()
        .ok_or_else(|| anyhow!("transfer destination has no parent directory"))?;
    let name = planned
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| anyhow!("invalid transfer file name"))?;
    fs::create_dir_all(parent).with_context(|| format!("failed to create {}", parent.display()))?;

    let mut used = HashSet::new();
    loop {
        let candidate = unique_destination_path(parent, name, &mut used);
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(_) => return Ok(candidate),
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(err) => {
                return Err(err)
                    .with_context(|| format!("failed to create {}", candidate.display()));
            }
        }
    }
}

pub fn cleanup_transfer(transfer: IncomingTransfer) {
    let mut temp_paths = Vec::with_capacity(transfer.files.len());
    for mut file in transfer.files.into_values() {
        file.file.take();
        temp_paths.push(file.temp_path);
    }
    cleanup_temp_paths(&temp_paths);
}

fn cleanup_temp_paths(paths: &[PathBuf]) {
    for path in paths {
        let _ = fs::remove_file(path);
    }
}

pub fn read_file_chunk(file: &mut File, buffer: &mut [u8]) -> Result<usize> {
    use std::io::Read;
    file.read(buffer).context("failed to read file chunk")
}

pub fn safe_relative_file_name(input: &str) -> Result<String> {
    let path = Path::new(input);
    if path.components().count() != 1 {
        return Err(anyhow!(
            "nested or absolute transfer paths are not supported"
        ));
    }
    match path.components().next() {
        Some(Component::Normal(name)) => name
            .to_str()
            .map(sanitize_file_name)
            .filter(|name| !name.is_empty())
            .ok_or_else(|| anyhow!("invalid transfer file name")),
        _ => Err(anyhow!("invalid transfer file name")),
    }
}

fn sanitize_file_name(input: &str) -> String {
    let reserved = ['<', '>', ':', '"', '/', '\\', '|', '?', '*'];
    let name = input
        .chars()
        .map(|ch| {
            if ch.is_control() || reserved.contains(&ch) {
                '_'
            } else {
                ch
            }
        })
        .collect::<String>();
    let trimmed = name.trim().trim_matches('.').to_string();
    if trimmed.is_empty() {
        "file".to_string()
    } else {
        trimmed
    }
}

fn dedupe_key(name: &str) -> String {
    #[cfg(windows)]
    {
        name.to_ascii_lowercase()
    }
    #[cfg(not(windows))]
    {
        name.to_string()
    }
}

fn unique_name_with(
    base: &str,
    used: &mut HashSet<String>,
    is_taken: impl Fn(&str) -> bool,
) -> String {
    let base_key = dedupe_key(base);
    if !used.contains(&base_key) && !is_taken(base) {
        used.insert(base_key);
        return base.to_string();
    }
    let stem = Path::new(base)
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("file");
    let extension = Path::new(base).extension().and_then(|ext| ext.to_str());
    for index in 2_u32.. {
        let candidate = match extension {
            Some(extension) => format!("{stem} ({index}).{extension}"),
            None => format!("{stem} ({index})"),
        };
        let candidate_key = dedupe_key(&candidate);
        if !used.contains(&candidate_key) && !is_taken(&candidate) {
            used.insert(candidate_key);
            return candidate;
        }
    }
    unreachable!("u32 index space exhausted while deduplicating file names")
}

fn unique_file_name(base: &str, used: &mut HashSet<String>) -> String {
    unique_name_with(base, used, |_| false)
}

fn unique_destination_path(
    destination_dir: &Path,
    file_name: &str,
    used: &mut HashSet<String>,
) -> PathBuf {
    let name = unique_name_with(file_name, used, |candidate| {
        destination_dir.join(candidate).exists()
    });
    destination_dir.join(name)
}

pub fn fallback_download_dir() -> PathBuf {
    directories::UserDirs::new()
        .and_then(|dirs| dirs.download_dir().map(Path::to_path_buf))
        .unwrap_or_else(std::env::temp_dir)
        .join("Crabpaste")
}

#[cfg(test)]
mod tests {
    use super::{
        append_chunk, finish_transfer, prepare_incoming_transfer, safe_relative_file_name,
        FILE_CHUNK_BYTES,
    };
    use crate::types::FileTransferFile;
    use std::fs;
    use std::path::PathBuf;

    struct TempTestDir(PathBuf);

    impl TempTestDir {
        fn new(name: &str) -> Self {
            let path = PathBuf::from("target")
                .join("test-drop")
                .join(format!("{name}-{}", uuid::Uuid::new_v4()));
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

    #[test]
    fn safe_relative_file_name_rejects_nested_and_absolute_paths() {
        assert!(safe_relative_file_name("report.txt").is_ok());
        assert!(safe_relative_file_name("../secret.txt").is_err());
        assert!(safe_relative_file_name("nested/report.txt").is_err());
        assert!(safe_relative_file_name("C:\\secret.txt").is_err());
    }

    #[test]
    fn incoming_transfer_deduplicates_file_names() {
        let dir = TempTestDir::new("dedupe");
        let transfer = prepare_incoming_transfer(
            "peer".to_string(),
            "transfer",
            dir.to_path_buf(),
            &[
                FileTransferFile {
                    relative_path: "report:txt".to_string(),
                    size: 1,
                },
                FileTransferFile {
                    relative_path: "report?txt".to_string(),
                    size: 1,
                },
            ],
        )
        .unwrap();

        let mut names = transfer
            .files
            .values()
            .map(|file| {
                file.final_path
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .to_string()
            })
            .collect::<Vec<_>>();
        names.sort();
        assert_eq!(names, vec!["report_txt", "report_txt (2)"]);
        drop(transfer);
    }

    #[test]
    fn incoming_transfer_deduplicates_existing_destination_without_double_suffix() {
        let dir = TempTestDir::new("dedupe-existing");
        fs::write(dir.join("a.txt"), b"1").unwrap();
        fs::write(dir.join("a (2).txt"), b"2").unwrap();
        let transfer = prepare_incoming_transfer(
            "peer".to_string(),
            "transfer",
            dir.to_path_buf(),
            &[
                FileTransferFile {
                    relative_path: "a.txt".to_string(),
                    size: 1,
                },
                FileTransferFile {
                    relative_path: "a.txt".to_string(),
                    size: 1,
                },
            ],
        );
        assert!(transfer.is_err(), "duplicate wire paths still rejected");

        let transfer = prepare_incoming_transfer(
            "peer".to_string(),
            "transfer",
            dir.to_path_buf(),
            &[FileTransferFile {
                relative_path: "a.txt".to_string(),
                size: 1,
            }],
        )
        .unwrap();
        assert_eq!(
            transfer.files["a.txt"]
                .final_path
                .file_name()
                .unwrap()
                .to_string_lossy(),
            "a (3).txt"
        );
        drop(transfer);
    }

    #[test]
    fn incoming_transfer_rejects_duplicate_wire_paths() {
        let dir = TempTestDir::new("duplicate-wire-path");
        let result = prepare_incoming_transfer(
            "peer".to_string(),
            "transfer",
            dir.to_path_buf(),
            &[
                FileTransferFile {
                    relative_path: "report.txt".to_string(),
                    size: 1,
                },
                FileTransferFile {
                    relative_path: "report.txt".to_string(),
                    size: 2,
                },
            ],
        );

        assert!(result.is_err());
    }

    #[test]
    fn incoming_transfer_rejects_unbounded_total_size() {
        let dir = TempTestDir::new("too-large");
        let result = prepare_incoming_transfer(
            "peer".to_string(),
            "transfer",
            dir.to_path_buf(),
            &[FileTransferFile {
                relative_path: "huge.bin".to_string(),
                size: u64::MAX,
            }],
        );

        assert!(result.is_err());
    }

    #[test]
    fn prepare_incoming_transfer_creates_empty_temp_files() {
        let dir = TempTestDir::new("temp-created");
        let mut transfer = prepare_incoming_transfer(
            "peer".to_string(),
            "transfer",
            dir.to_path_buf(),
            &[FileTransferFile {
                relative_path: "report.txt".to_string(),
                size: 1,
            }],
        )
        .unwrap();
        let file = transfer.files.get_mut("report.txt").unwrap();

        assert_eq!(fs::read(&file.temp_path).unwrap(), b"");
        append_chunk(file, 0, b"x").unwrap();

        let saved = finish_transfer(transfer).unwrap();
        assert_eq!(fs::read(&saved[0]).unwrap(), b"x");
    }

    #[test]
    fn append_chunk_rejects_oversized_chunk() {
        let dir = TempTestDir::new("oversized-chunk");
        let mut transfer = prepare_incoming_transfer(
            "peer".to_string(),
            "transfer",
            dir.to_path_buf(),
            &[FileTransferFile {
                relative_path: "big.bin".to_string(),
                size: (FILE_CHUNK_BYTES as u64) * 4,
            }],
        )
        .unwrap();
        let file = transfer.files.get_mut("big.bin").unwrap();

        let oversized = vec![0_u8; FILE_CHUNK_BYTES + 1];
        assert!(append_chunk(file, 0, &oversized).is_err());
        assert_eq!(file.received_size, 0);

        let exact = vec![0_u8; FILE_CHUNK_BYTES];
        append_chunk(file, 0, &exact).unwrap();
        assert_eq!(file.received_size, FILE_CHUNK_BYTES as u64);
        drop(transfer);
    }

    #[test]
    fn failed_second_rename_rolls_back_committed_files() {
        let dir = TempTestDir::new("rollback");
        let mut transfer = prepare_incoming_transfer(
            "peer".to_string(),
            "transfer",
            dir.to_path_buf(),
            &[
                FileTransferFile {
                    relative_path: "a-good.txt".to_string(),
                    size: 1,
                },
                FileTransferFile {
                    relative_path: "z-bad.txt".to_string(),
                    size: 1,
                },
            ],
        )
        .unwrap();
        append_chunk(transfer.files.get_mut("a-good.txt").unwrap(), 0, b"x").unwrap();
        append_chunk(transfer.files.get_mut("z-bad.txt").unwrap(), 0, b"x").unwrap();
        let temp_paths = transfer
            .files
            .values()
            .map(|file| file.temp_path.clone())
            .collect::<Vec<_>>();
        // Sabotage the second commit (sorted order): its parent "directory"
        // is a regular file, so the final file cannot be created.
        fs::write(dir.join("z-file"), b"").unwrap();
        transfer.files.get_mut("z-bad.txt").unwrap().final_path =
            dir.join("z-file").join("z-bad.txt");

        assert!(finish_transfer(transfer).is_err());

        assert!(
            !dir.join("a-good.txt").exists(),
            "first committed file must be rolled back"
        );
        for temp_path in temp_paths {
            assert!(!temp_path.exists(), "temp files must be cleaned up");
        }
    }

    #[test]
    fn overlapping_transfers_with_the_same_name_keep_both_files() {
        let dir = TempTestDir::new("overlap");
        let start = |id: &str| {
            prepare_incoming_transfer(
                "peer".to_string(),
                id,
                dir.to_path_buf(),
                &[FileTransferFile {
                    relative_path: "a.txt".to_string(),
                    size: 1,
                }],
            )
            .unwrap()
        };
        let mut first = start("first");
        let mut second = start("second");
        append_chunk(first.files.get_mut("a.txt").unwrap(), 0, b"1").unwrap();
        append_chunk(second.files.get_mut("a.txt").unwrap(), 0, b"2").unwrap();

        let first = finish_transfer(first).unwrap();
        let second = finish_transfer(second).unwrap();

        assert_eq!(first, vec![dir.join("a.txt")]);
        assert_eq!(second, vec![dir.join("a (2).txt")]);
        assert_eq!(fs::read(&first[0]).unwrap(), b"1");
        assert_eq!(fs::read(&second[0]).unwrap(), b"2");
    }

    #[test]
    fn zero_byte_file_finishes_as_empty_file() {
        let dir = TempTestDir::new("zero-byte");
        let transfer = prepare_incoming_transfer(
            "peer".to_string(),
            "transfer",
            dir.to_path_buf(),
            &[FileTransferFile {
                relative_path: "empty.txt".to_string(),
                size: 0,
            }],
        )
        .unwrap();

        let saved = finish_transfer(transfer).unwrap();
        assert_eq!(fs::read(&saved[0]).unwrap(), b"");
    }
}
