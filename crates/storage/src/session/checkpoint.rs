use super::*;
use ring::digest::{Context, SHA256};
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;

#[derive(Default, Serialize, Deserialize)]
pub(super) struct Checkpoint {
    digest: [u8; 32],
    offset: u64,
    overhead: u64,
}

impl Checkpoint {
    pub(super) fn note_metadata(&mut self, offset: u64, length: usize) {
        self.offset = offset;
        self.overhead += length as u64;
    }

    pub(super) fn push(&mut self, row: &ChatMessage) -> io::Result<()> {
        let ChatMessage {
            id,
            role,
            content,
            reasoning_content,
            tool_calls,
            tool_call_id,
            name,
        } = row;
        let mut hash = Context::new(&SHA256);
        hash.update(&self.digest);
        let fields = serde_json::to_vec(&(
            id,
            role,
            reasoning_content,
            tool_calls,
            tool_call_id,
            name,
            content.is_string(),
        ))?;
        hash.update(&fields);
        if let Some(text) = content.as_str() {
            hash.update(text.as_bytes());
        } else {
            hash.update(&serde_json::to_vec(content)?);
        }
        self.digest.copy_from_slice(hash.finish().as_ref());
        Ok(())
    }
}

fn read_at(file: &mut File, offset: u64) -> io::Result<SessionLine> {
    file.seek(SeekFrom::Start(offset))?;
    let mut line = Vec::new();
    BufReader::new(file)
        .take(blockcell_jsonl::MAX_LINE as u64 + 1)
        .read_until(b'\n', &mut line)?;
    if line.len() > blockcell_jsonl::MAX_LINE {
        return Err(io::Error::new(
            io::ErrorKind::FileTooLarge,
            "session metadata too large",
        ));
    }
    Ok(serde_json::from_slice(&line)?)
}

pub(super) fn latest(path: &Path) -> io::Result<SessionLine> {
    let mut file = File::open(path)?;
    if let Some(checkpoint) = stats(path, &mut file).and_then(|state| state.checkpoint) {
        if let Ok(line @ SessionLine::Metadata { .. }) = read_at(&mut file, checkpoint.offset) {
            return Ok(line);
        }
    }
    recover_metadata(&mut file)
}

pub(super) fn recover_metadata(file: &mut File) -> io::Result<SessionLine> {
    let mut latest = read_at(file, 0)?;
    if matches!(
        latest,
        SessionLine::Metadata {
            checkpoints: true,
            ..
        }
    ) {
        let size = file.metadata()?.len();
        blockcell_jsonl::scan(file, 0..size, |offset, line| {
            if offset != 0 && line.starts_with(br#"{"_type":"metadata""#) {
                if let Ok(record @ SessionLine::Metadata { .. }) = serde_json::from_slice(line) {
                    latest = record;
                }
            }
            Ok(())
        })?;
    }
    Ok(latest)
}

pub(super) struct Prefix {
    path: std::path::PathBuf,
    count: usize,
    digest: [u8; 32],
}

impl Prefix {
    pub(super) fn new(path: std::path::PathBuf, count: usize, saved: Checkpoint) -> Self {
        Self {
            path,
            count,
            digest: saved.digest,
        }
    }
}

pub(super) fn try_append(
    path: &Path,
    rows: &[ChatMessage],
    metadata: &Value,
    snapshot: Option<&Prefix>,
) -> Result<bool> {
    let mut file = File::open(path)?;
    let Some(AppendState {
        stamp,
        count: Some(count),
        checkpoint: Some(mut checkpoint),
        created_at,
        ..
    }) = stats(path, &mut file)
    else {
        return Ok(false);
    };
    let Some((prefix, suffix)) = rows.split_at_checked(count) else {
        return Ok(false);
    };
    let mut expected = Checkpoint::default();
    let verified = snapshot.filter(|saved| saved.path == path && saved.count <= count);
    if let Some(saved) = verified {
        expected.digest = saved.digest;
    }
    for row in &prefix[verified.map_or(0, |saved| saved.count)..] {
        expected.push(row)?;
    }
    if expected.digest != checkpoint.digest {
        return Ok(false);
    }
    let now = chrono::Utc::now().to_rfc3339();
    let header = SessionLine::Metadata {
        checkpoints: true,
        created_at: created_at.clone(),
        updated_at: now.clone(),
        metadata: metadata.clone(),
    };
    let mut bytes = Vec::new();
    let mut offsets = Vec::new();
    for row in suffix {
        let start = bytes.len();
        offsets.push((stamp.size + start as u64, row));
        serde_json::to_writer(&mut bytes, row)?;
        bytes.push(b'\n');
        if bytes.len() - start > blockcell_jsonl::MAX_LINE || bytes.len() > 8 * 1024 * 1024 {
            return Ok(false);
        }
        checkpoint.push(row)?;
    }
    let start = bytes.len();
    serde_json::to_writer(&mut bytes, &header)?;
    bytes.push(b'\n');
    let extra = (bytes.len() - start) as u64;
    checkpoint.note_metadata(stamp.size + start as u64, bytes.len() - start);
    if extra > blockcell_jsonl::MAX_LINE as u64
        || checkpoint.overhead > (stamp.size / 4).max(1024 * 1024)
    {
        return Ok(false);
    }
    let index = pages::existing(path, &mut file).ok();
    let mut file = OpenOptions::new().read(true).append(true).open(path)?;
    blockcell_jsonl::append_bytes(&mut file, &bytes)?;
    let _ = std::fs::remove_file(path.with_extension("draft"));
    if let Err(error) = save_stats(path, &created_at, &now, Some(rows.len()), Some(checkpoint)) {
        tracing::warn!(%error, "Checkpoint committed, statistics will be rebuilt");
    }
    if let Some(index) = index {
        if let Err(error) =
            pages::extend_batch(path, &mut file, index, Some(prefix), &offsets, metadata)
        {
            debug!(%error, "Checkpoint committed, rebuilding index on next read");
        }
    }
    Ok(true)
}
