use super::*;
use blockcell_jsonl::index::{Builder, Index, Stamp};
use blockcell_jsonl::scan;
use serde_json::json;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;

type Turns = Index<3>;
const MAX_PAGE: u64 = 128 * 1024 * 1024;

pub struct SessionPage {
    pub messages: Vec<ChatMessage>,
    pub metadata: Value,
    pub start: u64,
    pub offset: u64,
    pub turns: Vec<u64>,
    pub index: Vec<Value>,
    pub total: u64,
    pub generation: u64,
}

fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "invalid session index")
}

fn event(writer: &mut impl Write, builder: &mut Builder<3>, value: Value) -> io::Result<()> {
    let bytes = serde_json::to_vec(&value)?;
    writer.write_all(&(bytes.len() as u64).to_le_bytes())?;
    writer.write_all(&crc32fast::hash(&bytes).to_le_bytes())?;
    writer.write_all(&bytes)?;
    builder.header.extra[1] += 12 + bytes.len() as u64;
    Ok(())
}

fn record(
    builder: &mut Builder<3>,
    writer: &mut impl Write,
    byte: u64,
    row: &ChatMessage,
    metadata: &Value,
) -> io::Result<()> {
    let [position, summary, _, _] = builder.header.extra;
    if position == 0 || row.role == "user" {
        builder.push([byte, position, summary])?;
        let question = if row.role == "user" {
            question_preview(&row.content)
        } else {
            String::new()
        };
        event(
            writer,
            builder,
            json!({"offset":position,"id":row.id,"question":question,"tools":[]}),
        )?;
    }
    if let Some(calls) = &row.tool_calls {
        let calls: Vec<_> = calls
            .iter()
            .map(|call| json!({"id":call.id,"function":{"name":call.name}}))
            .collect();
        event(
            writer,
            builder,
            json!({"role":"assistant","tool_calls":calls,"position":position}),
        )?;
    } else if row.role == "tool" {
        event(
            writer,
            builder,
            json!({"role":"tool","id":row.id,"tool_call_id":row.tool_call_id,"content":tool_index(row.content.clone())}),
        )?;
    }
    track_pending(builder, position, row, metadata);
    builder.header.extra[0] += 1;
    Ok(())
}

fn track_pending(builder: &mut Builder<3>, position: u64, row: &ChatMessage, metadata: &Value) {
    let anchor = builder.header.extra[2];
    if let (Some(pending), Some(id)) = (metadata.get("pending_reply"), row.id.as_deref()) {
        if anchor == 0 && pending["after_id"].as_str() == Some(id) && pending["turn_id"].is_string()
        {
            builder.header.extra[2] = position + 1;
        }
        if id
            .strip_suffix(":incomplete")
            .is_some_and(|turn| Some(turn) == pending["turn_id"].as_str())
        {
            builder.header.extra[3] = 1;
        }
    }
}

pub(super) fn existing(path: &Path, file: &mut File) -> io::Result<Turns> {
    let index = Turns::open(&path.with_extension("turns.idx"), &Stamp::read(file)?)?;
    let mut outline = File::open(path.with_extension("outline"))?;
    let mut generation = [0; 8];
    outline.read_exact(&mut generation)?;
    if u64::from_le_bytes(generation) != index.header.generation
        || outline.metadata()?.len() != index.header.extra[1]
    {
        return Err(invalid());
    }
    Ok(index)
}

fn rebuild(path: &Path, file: &mut File, metadata: &Value) -> io::Result<Turns> {
    let stamp = Stamp::read(file)?;
    let size = stamp.size;
    let generation = uuid::Uuid::new_v4().as_u128() as u64;
    let mut outline = tempfile::NamedTempFile::new_in(path.parent().ok_or_else(invalid)?)?;
    Turns::build(
        &path.with_extension("turns.idx"),
        stamp,
        generation,
        |builder| {
            let mut writer = BufWriter::new(outline.as_file_mut());
            writer.write_all(&generation.to_le_bytes())?;
            builder.header.extra[1] = 8;
            scan(file, 0..size, |position, line| {
                if let Ok(row) = serde_json::from_slice::<ChatMessage>(line) {
                    record(builder, &mut writer, position, &row, metadata)?;
                }
                Ok(())
            })?;
            writer.flush()?;
            drop(writer);
            outline
                .persist(path.with_extension("outline"))
                .map_err(|error| error.error)?;
            Ok(())
        },
    )
}

pub(super) fn extend(
    path: &Path,
    file: &mut File,
    index: Turns,
    message: &ChatMessage,
    length: u64,
    metadata: &Value,
) -> io::Result<()> {
    let position = file.metadata()?.len() - length;
    extend_batch(path, file, index, None, &[(position, message)], metadata)
}

pub(super) fn extend_batch(
    path: &Path,
    file: &mut File,
    index: Turns,
    prefix: Option<&[ChatMessage]>,
    rows: &[(u64, &ChatMessage)],
    metadata: &Value,
) -> io::Result<()> {
    let stamp = Stamp::read(file)?;
    let mut writer = OpenOptions::new()
        .append(true)
        .open(path.with_extension("outline"))?;
    index.extend(&path.with_extension("turns.idx"), stamp, |builder| {
        if let Some(prefix) = prefix {
            if prefix.len() as u64 != builder.header.extra[0] {
                return Err(invalid());
            }
            builder.header.extra[2..].fill(0);
            if metadata.get("pending_reply").is_some() {
                for (position, row) in prefix.iter().enumerate() {
                    track_pending(builder, position as u64, row, metadata);
                }
            }
        }
        for &(position, row) in rows {
            record(builder, &mut writer, position, row, metadata)?;
        }
        Ok(())
    })?;
    Ok(())
}

fn boundary(index: &mut Turns, turn: u64) -> io::Result<[u64; 3]> {
    let header = &index.header;
    if turn == header.count {
        return Ok([header.stamp.size, header.extra[0], header.extra[1]]);
    }
    index.get(turn)
}

fn projected(index: &Turns, position: u64) -> u64 {
    let [_, _, anchor, duplicate] = index.header.extra;
    position + u64::from(anchor != 0 && position >= anchor && duplicate == 0)
}

fn outline(
    path: &Path,
    index: &mut Turns,
    start: u64,
    end: u64,
    metadata: &Value,
) -> io::Result<Vec<Value>> {
    let mut rows: Vec<Value> = Vec::new();
    if end <= start {
        return Ok(rows);
    }
    let begin = boundary(index, start)?[2];
    let finish = boundary(index, end)?[2];
    let mut file = File::open(path.with_extension("outline"))?;
    file.seek(SeekFrom::Start(begin))?;
    let mut reader = BufReader::new(file).take(finish.checked_sub(begin).ok_or_else(invalid)?);
    while reader.limit() > 0 {
        let mut length = [0; 8];
        let mut checksum = [0; 4];
        reader.read_exact(&mut length)?;
        reader.read_exact(&mut checksum)?;
        let length = u64::from_le_bytes(length);
        if length > reader.limit() || length > MAX_PAGE {
            return Err(invalid());
        }
        let mut bytes = vec![0; length as usize];
        reader.read_exact(&mut bytes)?;
        if checksum != crc32fast::hash(&bytes).to_le_bytes() {
            return Err(invalid());
        }
        let mut item: Value = serde_json::from_slice(&bytes)?;
        if let Some(offset) = item["offset"].as_u64() {
            item["offset"] = projected(index, offset).into();
            rows.push(item);
        } else {
            if let Some(pos) = item["position"].as_u64() {
                item["position"] = projected(index, pos).into();
            }
            if let Some(annotation) = item["id"]
                .as_str()
                .and_then(|id| metadata["message_annotations"].get(id))
            {
                item["outcome"] = annotation["outcome"].clone();
                item["collaboration_task"] = annotation["collaboration_task"].clone();
            }
            rows.last_mut().ok_or_else(invalid)?["tools"]
                .as_array_mut()
                .ok_or_else(invalid)?
                .push(item);
        }
    }
    if rows.len() as u64 != end - start {
        return Err(invalid());
    }
    Ok(rows)
}

fn read_page(
    path: &Path,
    file: &mut File,
    index: &mut Turns,
    mut metadata: Value,
    before: Option<usize>,
    limit: usize,
    include_index: bool,
) -> io::Result<SessionPage> {
    let total = index.header.count;
    let end = before.map_or(total, |value| total.min(value as u64));
    let start = end.saturating_sub(limit.clamp(1, 100) as u64);
    let [begin, first, _] = boundary(index, start)?;
    let [finish, last, _] = boundary(index, end)?;
    if finish.saturating_sub(begin) > MAX_PAGE {
        return Err(io::Error::new(
            io::ErrorKind::FileTooLarge,
            "session page exceeds 128 MiB",
        ));
    }
    let mut turns = Vec::new();
    for turn in start..end {
        let position = index.get(turn)?[1];
        turns.push(projected(index, position));
    }
    let mut messages = Vec::new();
    scan(file, begin..finish, |_, line| {
        if let Ok(row) = serde_json::from_slice::<ChatMessage>(line) {
            messages.push(row);
        }
        Ok(())
    })?;
    if first.checked_add(messages.len() as u64) != Some(last) {
        return Err(invalid());
    }
    let [_, _, anchor, duplicate] = index.header.extra;
    if first < anchor && anchor <= last && duplicate == 0 {
        blockcell_runtime_api::session::materialize_pending_reply(&mut messages, &mut metadata);
    }
    let summaries = if include_index {
        outline(path, index, 0, start, &metadata)?
    } else {
        Vec::new()
    };
    Ok(SessionPage {
        messages,
        metadata,
        start,
        offset: projected(index, first),
        turns,
        index: summaries,
        total,
        generation: index.header.generation,
    })
}

impl SessionStore {
    pub fn history_preview(&self, key: &str, limit: usize) -> Result<Option<SessionPage>> {
        let path = self.read_path(key);
        if path.metadata()?.len() < 4 * 1024 * 1024 {
            return Ok(None);
        }
        let _lock = lock_shared(&path)?;
        let mut file = File::open(&path)?;
        if existing(&path, &mut file).is_ok() {
            return Ok(None);
        }
        let metadata = self.load_metadata(key)?;
        if metadata.get("pending_reply").is_some() {
            return Ok(None);
        }
        let limit = limit.clamp(1, 100);
        let mut count = limit * 3;
        while count <= 16384 {
            let Ok(bytes) = blockcell_jsonl::reverse_lines(&mut file, count, 8 * 1024 * 1024)
            else {
                break;
            };
            let mut messages = Vec::new();
            let mut turns = Vec::new();
            for line in bytes.split(|byte| *byte == b'\n').rev() {
                if let Ok(row) = serde_json::from_slice::<ChatMessage>(line) {
                    let user = row.role == "user";
                    messages.push(row);
                    if user {
                        turns.push(messages.len() as u64);
                    }
                    if turns.len() == limit {
                        messages.reverse();
                        turns.reverse();
                        for offset in &mut turns {
                            *offset = messages.len() as u64 - *offset;
                        }
                        return Ok(Some(SessionPage {
                            messages,
                            metadata,
                            start: 0,
                            offset: 0,
                            turns,
                            index: Vec::new(),
                            total: limit as u64,
                            generation: 0,
                        }));
                    }
                }
            }
            if bytes.len() as u64 == file.metadata()?.len() {
                break;
            }
            count *= 2;
        }
        Ok(None)
    }

    pub fn history_outline(
        &self,
        key: &str,
        before: Option<usize>,
        limit: usize,
    ) -> Result<SessionPage> {
        self.with_index(key, |path, _, index, metadata| {
            let total = index.header.count;
            let end = before.map_or(total, |value| total.min(value as u64));
            let start = end.saturating_sub(limit.clamp(1, 512) as u64);
            let first = boundary(index, start)?[1];
            Ok(SessionPage {
                messages: Vec::new(),
                metadata: Value::Null,
                start,
                offset: projected(index, first),
                turns: Vec::new(),
                index: outline(path, index, start, end, &metadata)?,
                total,
                generation: index.header.generation,
            })
        })
    }

    fn with_index(
        &self,
        key: &str,
        read: impl Fn(&Path, &mut File, &mut Turns, Value) -> io::Result<SessionPage>,
    ) -> Result<SessionPage> {
        let path = self.read_path(key);
        let attempt = || -> Result<Option<SessionPage>> {
            let mut file = File::open(&path)?;
            let Ok(mut index) = existing(&path, &mut file) else {
                return Ok(None);
            };
            match read(&path, &mut file, &mut index, self.load_metadata(key)?) {
                Ok(page) => Ok(Some(page)),
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::InvalidData | io::ErrorKind::UnexpectedEof
                    ) =>
                {
                    debug!(%error,"Rebuilding session index");
                    Ok(None)
                }
                Err(error) => Err(error.into()),
            }
        };
        {
            let _lock = lock_shared(&path)?;
            if let Some(page) = attempt()? {
                return Ok(page);
            }
        }
        let _lock = lock_exclusive(&path)?;
        if let Some(page) = attempt()? {
            return Ok(page);
        }
        let mut file = File::open(&path)?;
        let metadata = self.load_metadata(key)?;
        let mut index = rebuild(&path, &mut file, &metadata)?;
        Ok(read(&path, &mut file, &mut index, metadata)?)
    }

    pub fn message_count(path: &Path) -> Result<usize> {
        if let Some(count) = Self::cached_count(path) {
            return Ok(count);
        }
        let _lock = lock_exclusive(path)?;
        if let Some(count) = Self::cached_count(path) {
            return Ok(count);
        }
        let mut file = File::open(path)?;
        let state = stats(path, &mut file);
        let size = file.metadata()?.len();
        let mut count = 0;
        let mut timestamps = None;
        let mut checkpoint = None;
        scan(&mut file, 0..size, |offset, line| {
            if offset == 0 || line.starts_with(br#"{"_type":"metadata""#) {
                if let Ok(SessionLine::Metadata {
                    checkpoints,
                    created_at,
                    updated_at,
                    ..
                }) = serde_json::from_slice(line)
                {
                    if offset == 0 && checkpoints {
                        checkpoint = Some(Checkpoint::default());
                    } else if let Some(current) = &mut checkpoint {
                        current.note_metadata(offset, line.len());
                    }
                    if !line.ends_with(b"\n") {
                        checkpoint = None;
                    }
                    timestamps = Some((created_at, updated_at));
                    return Ok(());
                }
            }
            if let Ok(row) = serde_json::from_slice::<ChatMessage>(line) {
                count += 1;
                if let Some(current) = &mut checkpoint {
                    current.push(&row)?;
                }
                if !line.ends_with(b"\n") {
                    checkpoint = None;
                }
            } else {
                checkpoint = None;
            }
            Ok(())
        })?;
        let (created, updated) = state
            .map(|state| (state.created_at, state.updated_at))
            .or(timestamps)
            .unwrap_or_default();
        if let Err(error) = save_stats(path, &created, &updated, Some(count), checkpoint) {
            debug!(%error, "Cannot cache session count");
        }
        Ok(count)
    }

    pub(super) fn cached_count(path: &Path) -> Option<usize> {
        let mut file = File::open(path).ok()?;
        if let Some(count) = stats(path, &mut file).and_then(|state| state.count) {
            return Some(count);
        }
        existing(path, &mut file).ok()?.header.extra[0]
            .try_into()
            .ok()
    }

    pub fn history_page(
        &self,
        key: &str,
        before: Option<usize>,
        limit: usize,
        include_index: bool,
    ) -> Result<SessionPage> {
        self.with_index(key, |path, file, index, metadata| {
            read_page(path, file, index, metadata, before, limit, include_index)
        })
    }
}

fn tool_index(mut value: serde_json::Value) -> serde_json::Value {
    if let Some(text) = value.as_str() {
        value = serde_json::from_str(text).unwrap_or_default();
    }
    let Some(fields) = value.as_object_mut() else {
        return serde_json::Value::Null;
    };
    fields.retain(|key, _| {
        matches!(
            key.as_str(),
            "path"
                | "to"
                | "from"
                | "type"
                | "status"
                | "bytes_written"
                | "task_id"
                | "exit_code"
                | "running"
                | "files"
        )
    });
    if let Some(files) = fields
        .get_mut("files")
        .and_then(|files| files.as_array_mut())
    {
        files.truncate(100);
        for file in files {
            let mut result = file
                .get_mut("result")
                .map(serde_json::Value::take)
                .unwrap_or_default();
            if let Some(fields) = result.as_object_mut() {
                fields.remove("files");
            } else {
                result = serde_json::Value::Null;
            }
            *file = serde_json::json!({"ok":file.get("ok"),"result":tool_index(result)});
        }
    }
    value
}

fn question_preview(content: &serde_json::Value) -> String {
    if let Some(text) = content.as_str() {
        return text.chars().take(120).collect();
    }
    content
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|part| part.get("text")?.as_str())
        .flat_map(str::chars)
        .take(120)
        .collect()
}
