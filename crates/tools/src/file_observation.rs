//! Local filesystem facts. No admission or approval decisions live here.
use blockcell_tool_api::file_observation::{
    ToolFileMetadata, ToolFileObservationOps, ToolFilePreview, ToolFileReadSnapshot,
    ToolFileVersion,
};
use sha2::{Digest, Sha256};
use std::{
    io::{self, Read},
    path::{Path, PathBuf},
};

pub struct LocalToolFileObservation;

fn version(metadata: &std::fs::Metadata) -> io::Result<ToolFileVersion> {
    Ok(ToolFileVersion {
        len: metadata.len(),
        modified: metadata.modified()?,
    })
}

impl ToolFileObservationOps for LocalToolFileObservation {
    fn metadata(&self, path: &Path) -> io::Result<Option<ToolFileMetadata>> {
        match std::fs::metadata(path) {
            Ok(metadata) => Ok(Some(ToolFileMetadata {
                version: version(&metadata)?,
                is_file: metadata.is_file(),
            })),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    fn preview(
        &self,
        path: &Path,
        max_bytes: usize,
        max_chars: usize,
    ) -> io::Result<ToolFilePreview> {
        let file = std::fs::File::open(path)?;
        let mut bytes = Vec::new();
        file.take(max_bytes.saturating_add(1) as u64)
            .read_to_end(&mut bytes)?;
        let text = String::from_utf8_lossy(&bytes);
        let mut chars = text.chars();
        let content = chars.by_ref().take(max_chars).collect();
        let truncated = chars.next().is_some() || bytes.len() > max_bytes;
        Ok(ToolFilePreview { content, truncated })
    }

    fn read_snapshot(&self, path: &Path) -> io::Result<ToolFileReadSnapshot> {
        let mut file = std::fs::File::open(path)?;
        let before = version(&file.metadata()?)?;
        let mut content = Vec::new();
        file.read_to_end(&mut content)?;
        let after = version(&file.metadata()?)?;
        if before != after || after.len != content.len() as u64 {
            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "File changed during observation",
            ));
        }
        let sha256 = format!("{:x}", Sha256::digest(&content));
        Ok(ToolFileReadSnapshot {
            version: after,
            content,
            sha256,
        })
    }

    fn canonicalize(&self, path: &Path) -> io::Result<PathBuf> {
        std::fs::canonicalize(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshot_hash_and_version_describe_the_same_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("script.py");
        let content = b"print('first snapshot')\n";
        std::fs::write(&path, content).unwrap();
        let observer = LocalToolFileObservation;
        let snapshot = observer.read_snapshot(&path).unwrap();
        assert_eq!(snapshot.content, content);
        assert_eq!(snapshot.version.len, content.len() as u64);
        assert_eq!(snapshot.sha256, format!("{:x}", Sha256::digest(content)));
        std::fs::write(&path, "replacement").unwrap();
        assert_eq!(snapshot.content, content);
        assert_ne!(
            observer.read_snapshot(&path).unwrap().sha256,
            snapshot.sha256
        );
    }

    #[test]
    fn preview_is_bounded_and_missing_metadata_is_distinct_from_read_failure() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("content.txt");
        let observer = LocalToolFileObservation;
        assert_eq!(observer.metadata(&path).unwrap(), None);
        assert!(observer.read_snapshot(&path).is_err());
        std::fs::write(&path, "中文内容abcdef").unwrap();
        let preview = observer.preview(&path, 8, 2).unwrap();
        assert_eq!(preview.content, "中文");
        assert!(preview.truncated);
        assert!(observer.metadata(&path).unwrap().unwrap().is_file);
        assert_eq!(
            observer.canonicalize(&path).unwrap(),
            std::fs::canonicalize(&path).unwrap()
        );
    }
}
