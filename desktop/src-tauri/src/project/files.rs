use super::*;
use base64::{engine::general_purpose::STANDARD, Engine};
use rustix::fs::{mkdirat, renameat_with, statat, RenameFlags};
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

pub(super) struct Replacement {
    token: String,
    files: HashMap<String, (String, String)>,
}

impl Project {
    pub(super) fn disk_stamp(&self, paths: &str) -> Result<Value> {
        use std::hash::{DefaultHasher, Hash, Hasher};
        if paths.len() > 128 * 1024 {
            return Err("监听路径过长".into());
        }
        let paths: Vec<String> = serde_json::from_str(paths).map_err(error)?;
        if paths.len() > 128 {
            return Err("监听路径过多".into());
        }
        let mut stamp = DefaultHasher::new();
        self.revision
            .load(std::sync::atomic::Ordering::Relaxed)
            .hash(&mut stamp);
        let root = self.handle.metadata().map_err(error)?;
        (root.mtime(), root.mtime_nsec()).hash(&mut stamp);
        for path in paths {
            if !path.split('/').all(valid) {
                return Err("无效监听路径".into());
            }
            path.hash(&mut stamp);
            if let Ok((parent, name)) = self.file_parent(&path) {
                if let Ok(meta) = statat(parent, name, AtFlags::SYMLINK_NOFOLLOW) {
                    (meta.st_ino, meta.st_size, meta.st_mtime, meta.st_mtime_nsec).hash(&mut stamp);
                }
            }
        }
        Ok(Value::String(stamp.finish().to_string()))
    }

    pub(super) fn watch(&mut self) {
        use notify::{RecursiveMode, Watcher};
        let revision = self.revision.clone();
        let root = self.root.clone();
        let Ok(mut watcher) =
            notify::recommended_watcher(move |result: notify::Result<notify::Event>| {
                if let Ok(event) = result {
                    if event.kind.is_access()
                        || (!event.paths.is_empty()
                            && event.paths.iter().all(|path| {
                                path.strip_prefix(&root).is_ok_and(|relative| {
                                    relative.iter().any(|part| {
                                        matches!(
                                            part.to_str(),
                                            Some(
                                                "node_modules"
                                                    | "target"
                                                    | ".venv"
                                                    | "__pycache__"
                                                    | "objects"
                                                    | "index.lock"
                                            )
                                        )
                                    })
                                })
                            }))
                    {
                        return;
                    }
                }
                revision.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            })
        else {
            return;
        };
        if watcher.watch(&self.root, RecursiveMode::Recursive).is_ok() {
            self.watcher = Some(watcher);
        }
    }

    pub(super) fn trash(&self, path: &str) -> Result<()> {
        use objc2_foundation::{NSFileManager, NSString, NSURL};
        if !self.trusted {
            return Err("只读项目不可移至废纸篓".into());
        }
        let (parent, name) = self.file_parent(path)?;
        let meta = statat(&parent, name, AtFlags::SYMLINK_NOFOLLOW).map_err(error)?;
        if !matches!(
            FileType::from_raw_mode(meta.st_mode),
            FileType::Directory | FileType::RegularFile
        ) {
            return Err("不支持链接或特殊文件".into());
        }
        let absolute = self.root.join(path);
        let current = absolute.symlink_metadata().map_err(error)?;
        if current.ino() != meta.st_ino
            || current.dev() != meta.st_dev as u64
            || absolute.canonicalize().map_err(error)? != absolute
        {
            return Err("文件位置变化，请刷新后重试".into());
        }
        let url = NSURL::fileURLWithPath(&NSString::from_str(
            absolute.to_str().ok_or("路径不是 UTF-8")?,
        ));
        NSFileManager::defaultManager()
            .trashItemAtURL_resultingItemURL_error(&url, None)
            .map_err(|_| "无法移至系统废纸篓，未执行永久删除".into())
    }

    pub(super) fn create(&self, path: &str, folder: bool) -> Result<()> {
        if !self.trusted {
            return Err("只读项目不可新建".into());
        }
        let (parent, name) = self.file_parent(path)?;
        if folder {
            mkdirat(parent, name, Mode::from_bits_truncate(0o755)).map_err(error)?;
        } else {
            openat(
                parent,
                name,
                OFlags::CREATE | OFlags::EXCL | OFlags::WRONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW,
                Mode::from_bits_truncate(0o644),
            )
            .map_err(error)?;
        }
        Ok(())
    }

    pub(super) fn rename(&self, path: &str, next: &str) -> Result<()> {
        if !self.trusted || !valid(next) {
            return Err("只读项目或无效名称".into());
        }
        let destination = path
            .rsplit_once('/')
            .map_or_else(|| next.to_owned(), |(dir, _)| format!("{dir}/{next}"));
        self.transfer(path, &destination, false)
    }

    pub(super) fn transfer(&self, path: &str, destination: &str, copy: bool) -> Result<()> {
        if !self.trusted || path == destination || destination.starts_with(&format!("{path}/")) {
            return Err("只读项目或无效目标位置".into());
        }
        let (parent, name) = self.file_parent(path)?;
        let (target, next) = self.file_parent(destination)?;
        if copy {
            let (source, meta) = Self::regular(&parent, name)?;
            let max = 32 * LIMIT as u64;
            if meta.len() > max {
                return Err("仅支持复制 32 MiB 以内的文件".into());
            }
            let temp = format!(".blockcell-{}", Uuid::new_v4());
            let mut output: File = openat(
                &target,
                &temp,
                OFlags::CREATE | OFlags::EXCL | OFlags::WRONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW,
                Mode::RUSR | Mode::WUSR,
            )
            .map_err(error)?
            .into();
            let result = (|| {
                if std::io::copy(&mut source.take(max + 1), &mut output).map_err(error)?
                    != meta.len()
                {
                    return Err("源文件大小变化，请重试".into());
                }
                rustix::fs::fchmod(
                    &output,
                    Mode::from_bits_truncate((meta.mode() & 0o777) as u16),
                )
                .map_err(error)?;
                output.sync_all().map_err(error)?;
                renameat_with(&target, &temp, &target, next, RenameFlags::NOREPLACE).map_err(error)
            })();
            if result.is_err() {
                let _ = unlinkat(&target, &temp, AtFlags::empty());
            }
            return result;
        }
        let meta = statat(&parent, name, AtFlags::SYMLINK_NOFOLLOW).map_err(error)?;
        if !matches!(
            FileType::from_raw_mode(meta.st_mode),
            FileType::Directory | FileType::RegularFile
        ) {
            return Err("不支持重命名链接或特殊文件".into());
        }
        renameat_with(&parent, name, &target, next, RenameFlags::NOREPLACE).map_err(error)
    }

    pub(super) fn media(&self, path: &str) -> Result<String> {
        if !matches!(
            path.rsplit('.')
                .next()
                .unwrap_or_default()
                .to_ascii_lowercase()
                .as_str(),
            "png" | "jpg" | "jpeg" | "gif" | "webp" | "avif" | "bmp" | "ico" | "pdf"
        ) {
            return Err("不支持该媒体格式".into());
        }
        let (parent, name) = self.file_parent(path)?;
        let (file, meta) = Self::regular(&parent, name)?;
        let max = 12 * LIMIT as u64;
        if meta.len() > max {
            return Err("预览文件不能超过 12 MiB".into());
        }
        let mut bytes = Vec::new();
        file.take(max + 1).read_to_end(&mut bytes).map_err(error)?;
        if bytes.len() as u64 > max {
            return Err("文件大小已变化".into());
        }
        Ok(STANDARD.encode(bytes))
    }

    pub(super) fn apply_replace(&self, token: &str, selection: &str) -> Result<Value> {
        let paths: std::collections::BTreeSet<String> =
            serde_json::from_str(selection).map_err(error)?;
        let mut pending = self.replacement.lock().map_err(error)?;
        let plan = pending
            .as_ref()
            .filter(|plan| plan.token == token)
            .ok_or("预览已过期，请重新预览")?;
        if !self.trusted
            || paths.is_empty()
            || self.closed.load(std::sync::atomic::Ordering::Acquire)
        {
            return Err("项目不可写或未选择文件".into());
        }
        for path in &paths {
            let (before, _) = plan.files.get(path).ok_or("文件不在预览范围内")?;
            if self.read(path)? != *before {
                return Err(format!("{path} 已变化，未写入任何文件，请重新预览"));
            }
        }
        let plan = pending.take().ok_or("预览已过期")?;
        drop(pending);
        for (completed, path) in paths.iter().enumerate() {
            let (before, after) = &plan.files[path];
            self.save(path, before, after).map_err(|reason| {
                format!("已替换 {completed} 个文件，{path} 写入失败：{reason}")
            })?;
        }
        Ok(json!(paths.len()))
    }

    pub(super) fn code_index(&self, options: &search::Options) -> Result<Value> {
        self.scan_inner(r"(?m)^[ \t]*(?:(?:export|default|async|pub|public|private|static|abstract)[ \t]+)*(?:class|function\*?|fn|def|struct|enum|trait|interface|type|const|func)[ \t]+([a-zA-Z_$][a-zA-Z0-9_$]{0,95})\b", "regex-case", None, true, options)
    }

    pub(super) fn scan_with(
        &self,
        query: &str,
        mode: &str,
        replacement: Option<&str>,
        options: &search::Options,
    ) -> Result<Value> {
        self.scan_inner(query, mode, replacement, false, options)
    }

    fn scan_inner(
        &self,
        query: &str,
        mode: &str,
        replacement: Option<&str>,
        indexing: bool,
        options: &search::Options,
    ) -> Result<Value> {
        let scope = search::Scope::new(options)?;
        let content = mode != "names";
        if query.len() > 256 || (content && query.is_empty()) {
            return Err("请输入有效的搜索词".into());
        }
        if let Some(value) = replacement {
            if !self.trusted || !content || value.len() > 1024 || value.contains(['\n', '\r', '\0'])
            {
                return Err("仅受信项目支持单行替换（最多 1024 字节）".into());
            }
        }
        let pattern = match mode {
            "names" | "literal" | "literal-case" => regex::escape(query),
            "regex" | "regex-case" => query.to_owned(),
            _ => return Err("无效搜索模式".into()),
        };
        let pattern = if options.whole && !indexing {
            format!(r"\b(?:{pattern})\b")
        } else {
            pattern
        };
        let matcher = regex::RegexBuilder::new(&pattern)
            .case_insensitive(!mode.ends_with("-case"))
            .size_limit(2 * LIMIT)
            .build()
            .map_err(error)?;
        let mut plan = Replacement {
            token: Uuid::new_v4().to_string(),
            files: HashMap::new(),
        };
        let mut preview_bytes = 0;
        let mut queue = VecDeque::from([(
            String::new(),
            Vec::<Arc<ignore::gitignore::Gitignore>>::new(),
        )]);
        let mut ranked = Vec::new();
        let needle = query.to_lowercase();
        let mut sent = 0;
        let mut progress_at = Instant::now();
        let mut items = Vec::new();
        let mut limited = false;
        let mut count = 0;
        let mut bytes = 0;
        let deadline = Instant::now() + Duration::from_secs(2);
        'scan: while let Some((dir, mut rules)) = queue.pop_front() {
            if options.cancelled(self) {
                return Err("已取消搜索".into());
            }
            let Ok(entries) = self.list(&dir) else {
                limited = true;
                continue;
            };
            if entries.iter().any(|entry| entry["name"] == ".gitignore") {
                match search::rules(self, &dir) {
                    Ok(local) => rules.push(Arc::new(local)),
                    Err(_) => {
                        limited = true;
                        continue;
                    }
                }
            }
            for entry in entries {
                if options.cancelled(self) {
                    return Err("已取消搜索".into());
                }
                if let Some(channel) = &options.progress {
                    if !indexing
                        && replacement.is_none()
                        && sent < items.len()
                        && progress_at.elapsed() >= Duration::from_millis(80)
                    {
                        channel.send(json!(&items[sent..])).map_err(error)?;
                        sent = items.len();
                        progress_at = Instant::now();
                    }
                }
                count += 1;
                if count > 15000
                    || bytes >= 32 * LIMIT
                    || Instant::now() >= deadline
                    || items.len() >= if indexing { 1500 } else { 100 }
                {
                    limited = true;
                    break 'scan;
                }
                let name = entry["name"].as_str().unwrap_or_default();
                let folder = entry["folder"] == true;
                let lower = name.to_ascii_lowercase();
                if lower.starts_with('.')
                    || lower.starts_with("id_")
                    || lower.starts_with("credentials")
                    || matches!(
                        lower.rsplit('.').next(),
                        Some("key" | "pem" | "p12" | "pfx" | "jks")
                    )
                    || (folder
                        && matches!(lower.as_str(), "dist" | "build" | "vendor" | "coverage"))
                {
                    continue;
                }
                let path = if dir.is_empty() {
                    name.to_owned()
                } else {
                    format!("{dir}/{name}")
                };
                if scope.skip(&path, folder)
                    || rules
                        .iter()
                        .rev()
                        .map(|rule| rule.matched(&path, folder))
                        .find(|hit| !hit.is_none())
                        .is_some_and(|hit| hit.is_ignore())
                {
                    continue;
                }
                if folder {
                    queue.push_back((path.clone(), rules.clone()));
                }
                if !scope.accepts(&path) {
                    continue;
                }
                if !content {
                    if let Some(score) = search::rank(&path, &needle, &options.recent) {
                        ranked.push((score, path, folder));
                    }
                } else if !folder {
                    if indexing
                        && !matches!(
                            lower.rsplit('.').next(),
                            Some(
                                "ts" | "tsx"
                                    | "js"
                                    | "jsx"
                                    | "mjs"
                                    | "rs"
                                    | "py"
                                    | "go"
                                    | "java"
                                    | "vue"
                                    | "swift"
                                    | "kt"
                                    | "cs"
                                    | "cpp"
                                    | "h"
                                    | "c"
                            )
                        )
                    {
                        continue;
                    }
                    let Ok((parent, file_name)) = self.file_parent(&path) else {
                        continue;
                    };
                    let Ok((file, meta)) = Self::regular(&parent, file_name) else {
                        continue;
                    };
                    if indexing && meta.len() > 256 * 1024 {
                        limited = true;
                        continue;
                    }
                    if meta.len() > LIMIT as u64 {
                        continue;
                    }
                    let mut data = Vec::new();
                    let result = file.take(LIMIT as u64 + 1).read_to_end(&mut data);
                    bytes += data.len();
                    if result.is_err() || data.len() > LIMIT || data.contains(&0) {
                        continue;
                    }
                    let Ok(text) = std::str::from_utf8(&data) else {
                        continue;
                    };
                    if indexing {
                        let mut offset = 0;
                        let mut line = 1;
                        let mut symbols = Vec::new();
                        for capture in matcher.captures_iter(text).take(25) {
                            if symbols.len() == 24 {
                                limited = true;
                                break;
                            }
                            let name = capture.get(1).unwrap();
                            line += text[offset..name.start()]
                                .bytes()
                                .filter(|byte| *byte == b'\n')
                                .count();
                            offset = name.start();
                            let column = text[..name.start()]
                                .rsplit('\n')
                                .next()
                                .unwrap_or_default()
                                .encode_utf16()
                                .count()
                                + 1;
                            symbols.push(json!({"name":name.as_str(),"line":line,"column":column}));
                        }
                        items.push(json!({"path":path,"symbols":symbols}));
                        continue;
                    }
                    let mut output = String::new();
                    let mut cursor = 0;
                    let mut offset = 0;
                    for (index, raw) in text.split_inclusive('\n').enumerate() {
                        if index % 256 == 0 && options.cancelled(self) {
                            return Err("已取消搜索".into());
                        }
                        if index % 256 == 0 && Instant::now() >= deadline {
                            limited = true;
                            break 'scan;
                        }
                        let start = offset;
                        offset += raw.len();
                        let line = raw
                            .strip_suffix("\r\n")
                            .or_else(|| raw.strip_suffix('\n'))
                            .unwrap_or(raw);
                        if !matcher.is_match(line) {
                            continue;
                        }
                        if items.len() >= 100 {
                            limited = true;
                            break 'scan;
                        }
                        if let Some(value) = replacement {
                            if line.len() > 4096 {
                                return Err(format!("{path} 包含超长匹配行，不支持批量替换"));
                            }
                            let mut next = String::new();
                            let mut end = 0;
                            let mut matches = 0;
                            for hit in matcher.find_iter(line) {
                                if hit.is_empty() {
                                    return Err("替换表达式不能匹配空文本".into());
                                }
                                next.push_str(&line[end..hit.start()]);
                                next.push_str(value);
                                end = hit.end();
                                matches += 1;
                                if next.len() > 8192 {
                                    return Err("替换后的单行过长".into());
                                }
                            }
                            next.push_str(&line[end..]);
                            if next == line {
                                continue;
                            }
                            output.push_str(&text[cursor..start]);
                            output.push_str(&next);
                            cursor = start + line.len();
                            items.push(json!({"path":path,"line":index+1,"snippet":line,"next":next,"count":matches}));
                        } else {
                            let mut previous = 0;
                            let mut column = 1;
                            for hit in matcher.find_iter(line) {
                                if items.len() >= 100 {
                                    limited = true;
                                    break 'scan;
                                }
                                column += line[previous..hit.start()].encode_utf16().count();
                                previous = hit.start();
                                items.push(search::hit(&path, line, index + 1, hit, column));
                            }
                        }
                    }
                    if cursor != 0 {
                        output.push_str(&text[cursor..]);
                        preview_bytes += text.len() + output.len();
                        if output.len() > LIMIT || preview_bytes > 16 * LIMIT {
                            return Err("替换结果过大，请缩小范围".into());
                        }
                        plan.files.insert(path, (text.to_owned(), output));
                    }
                }
            }
        }
        if !content {
            ranked.sort_unstable();
            limited |= ranked.len() > 100;
            items.extend(
                ranked
                    .into_iter()
                    .take(100)
                    .map(|(_, path, folder)| json!({"path":path,"folder":folder})),
            );
        }
        if replacement.is_some() {
            if limited {
                return Err(
                    "搜索范围超限或目录不可读，无法完整预览。请缩小范围（最多 100 行）".into(),
                );
            }
            let token = plan.token.clone();
            *self.replacement.lock().map_err(error)? = Some(plan);
            return Ok(json!({"items":items,"token":token}));
        }
        Ok(json!({"items":items,"limited":limited}))
    }
}
