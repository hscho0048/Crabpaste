use anyhow::{anyhow, Context, Result};
use std::collections::{HashMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Component, Path, PathBuf};

#[derive(Debug)]
pub struct IncomingFile {
    pub final_path: PathBuf,
    pub temp_path: PathBuf,
    pub expected_size: u64,
    pub received_size: u64,
}

#[derive(Debug)]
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

pub fn build_outbound_files(paths: Vec<PathBuf>) -> Result<Vec<OutboundFile>> {
    let mut used = HashSet::new();
    let mut files = Vec::new();
    let mut total_size = 0_u64;
    for path in paths {
        let metadata = match fs::metadata(&path) {
            Ok(metadata) if metadata.is_file() => metadata,
            _ => continue,
        };
        if files.len() >= MAX_TRANSFER_FILES {
            return Err(anyhow!("file transfer contains too many files"));
        }
        total_size = total_size
            .checked_add(metadata.len())
            .ok_or_else(|| anyhow!("file transfer size overflow"))?;
        if total_size > MAX_TRANSFER_BYTES {
            return Err(anyhow!("file transfer exceeds the maximum size"));
        }
        let Some(file_name) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        let relative_path = unique_file_name(sanitize_file_name(file_name), &mut used);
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
    if files.len() > MAX_TRANSFER_FILES {
        return Err(anyhow!("file transfer contains too many files"));
    }

    let mut seen_wire_paths = HashSet::new();
    let mut total_size = 0_u64;
    let mut planned = Vec::new();
    for file in files {
        if !seen_wire_paths.insert(file.relative_path.clone()) {
            return Err(anyhow!("duplicate file transfer path"));
        }
        total_size = total_size
            .checked_add(file.size)
            .ok_or_else(|| anyhow!("file transfer size overflow"))?;
        if total_size > MAX_TRANSFER_BYTES {
            return Err(anyhow!("file transfer exceeds the maximum size"));
        }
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
        if let Err(err) = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp_path)
        {
            cleanup_temp_paths(&created_temp_paths);
            return Err(err).with_context(|| format!("failed to create {}", temp_path.display()));
        }
        created_temp_paths.push(temp_path.clone());
        incoming.insert(
            wire_path,
            IncomingFile {
                final_path,
                temp_path,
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

    let mut output = OpenOptions::new()
        .append(true)
        .open(&file.temp_path)
        .with_context(|| format!("failed to open {}", file.temp_path.display()))?;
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
        if let Err(err) = commit_final_file(file) {
            // A partially committed transfer must not leave earlier files
            // behind: roll back what was already moved, then drop the temps.
            cleanup_temp_paths(&saved);
            cleanup_temp_paths(&temp_paths);
            return Err(err);
        }
        saved.push(file.final_path.clone());
    }
    Ok(saved)
}

fn commit_final_file(file: &IncomingFile) -> Result<()> {
    if let Some(parent) = file.final_path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("failed to create {}", parent.display()))?;
    }
    fs::rename(&file.temp_path, &file.final_path).with_context(|| {
        format!(
            "failed to move {} to {}",
            file.temp_path.display(),
            file.final_path.display()
        )
    })
}

pub fn cleanup_transfer(transfer: IncomingTransfer) {
    let temp_paths = transfer
        .files
        .values()
        .map(|file| file.temp_path.clone())
        .collect::<Vec<_>>();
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

fn unique_file_name(base: String, used: &mut HashSet<String>) -> String {
    if used.insert(base.clone()) {
        return base;
    }
    let stem = Path::new(&base)
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("file");
    let extension = Path::new(&base).extension().and_then(|ext| ext.to_str());
    for index in 2_u32.. {
        let candidate = match extension {
            Some(extension) => format!("{stem} ({index}).{extension}"),
            None => format!("{stem} ({index})"),
        };
        if used.insert(candidate.clone()) {
            return candidate;
        }
    }
    unreachable!("u32 index space exhausted while deduplicating file names")
}

fn unique_destination_path(
    destination_dir: &Path,
    file_name: &str,
    used: &mut HashSet<String>,
) -> PathBuf {
    let base = unique_file_name(file_name.to_string(), used);
    if !destination_dir.join(&base).exists() {
        return destination_dir.join(base);
    }

    let stem = Path::new(&base)
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("file");
    let extension = Path::new(&base).extension().and_then(|ext| ext.to_str());
    for index in 2_u32.. {
        let candidate = match extension {
            Some(extension) => format!("{stem} ({index}).{extension}"),
            None => format!("{stem} ({index})"),
        };
        if used.contains(&candidate) {
            continue;
        }
        let path = destination_dir.join(&candidate);
        if !path.exists() {
            used.insert(candidate);
            return path;
        }
    }
    unreachable!("u32 index space exhausted while deduplicating destination names")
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

    fn unique_test_dir(name: &str) -> PathBuf {
        let path = PathBuf::from("target")
            .join("test-drop")
            .join(format!("{name}-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&path).unwrap();
        path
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
        let transfer = prepare_incoming_transfer(
            "peer".to_string(),
            "transfer",
            unique_test_dir("dedupe"),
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
    }

    #[test]
    fn incoming_transfer_rejects_duplicate_wire_paths() {
        let result = prepare_incoming_transfer(
            "peer".to_string(),
            "transfer",
            unique_test_dir("duplicate-wire-path"),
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
        let result = prepare_incoming_transfer(
            "peer".to_string(),
            "transfer",
            unique_test_dir("too-large"),
            &[FileTransferFile {
                relative_path: "huge.bin".to_string(),
                size: u64::MAX,
            }],
        );

        assert!(result.is_err());
    }

    #[test]
    fn prepare_incoming_transfer_creates_empty_temp_files() {
        let mut transfer = prepare_incoming_transfer(
            "peer".to_string(),
            "transfer",
            unique_test_dir("temp-created"),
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
        let mut transfer = prepare_incoming_transfer(
            "peer".to_string(),
            "transfer",
            unique_test_dir("oversized-chunk"),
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
    }

    #[test]
    fn failed_second_rename_rolls_back_committed_files() {
        let dir = unique_test_dir("rollback");
        let mut transfer = prepare_incoming_transfer(
            "peer".to_string(),
            "transfer",
            dir.clone(),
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
        // Sabotage the second commit (sorted order): a non-empty directory
        // sits where the final file must land, so its rename fails.
        fs::create_dir_all(dir.join("z-bad.txt").join("occupied")).unwrap();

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
    fn zero_byte_file_finishes_as_empty_file() {
        let transfer = prepare_incoming_transfer(
            "peer".to_string(),
            "transfer",
            unique_test_dir("zero-byte"),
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
