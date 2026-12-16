use super::*;
use globset::{GlobBuilder, GlobSet, GlobSetBuilder};
use ignore::gitignore::{Gitignore, GitignoreBuilder};
use std::sync::atomic::Ordering;

#[derive(Default, serde::Deserialize)]
#[serde(default)]
pub(crate) struct Options {
    pub directory: String,
    pub include: String,
    pub exclude: String,
    pub whole: bool,
    pub recent: Vec<String>,
    pub request: usize,
    #[serde(skip)]
    pub progress: Option<tauri::ipc::Channel<Value>>,
}

impl Options {
    pub(super) fn cancelled(&self, project: &Project) -> bool {
        project.closed.load(Ordering::Relaxed)
            || (self.request != 0 && project.search_request.load(Ordering::Relaxed) != self.request)
    }
}

fn globs(input: &str) -> Result<GlobSet> {
    let mut builder = GlobSetBuilder::new();
    for pattern in input.split(',').map(str::trim).filter(|s| !s.is_empty()) {
        let pattern = pattern.trim_end_matches('/');
        let glob = if pattern.contains('/') {
            pattern.to_owned()
        } else {
            format!("**/{pattern}")
        };
        builder.add(
            GlobBuilder::new(&glob)
                .literal_separator(true)
                .build()
                .map_err(error)?,
        );
    }
    builder.build().map_err(error)
}

pub(super) struct Scope {
    directory: String,
    include: GlobSet,
    exclude: GlobSet,
}

impl Scope {
    pub fn new(options: &Options) -> Result<Self> {
        let directory = options.directory.trim_end_matches('/');
        if options.directory.starts_with('/')
            || options.directory.len() > 4096
            || (!directory.is_empty() && !directory.split('/').all(valid))
            || options.include.len() + options.exclude.len() > 1024
            || options.recent.len() > 32
        {
            return Err("请使用项目内的相对目录和简短的筛选条件".into());
        }
        Ok(Self {
            directory: if directory.is_empty() {
                String::new()
            } else {
                format!("{directory}/")
            },
            include: globs(&options.include)?,
            exclude: globs(&options.exclude)?,
        })
    }

    pub fn skip(&self, path: &str, folder: bool) -> bool {
        self.exclude.is_match(path)
            || (!path.starts_with(&self.directory)
                && !(folder && self.directory.starts_with(&format!("{path}/"))))
    }

    pub fn accepts(&self, path: &str) -> bool {
        path.starts_with(&self.directory)
            && (self.include.is_empty() || self.include.is_match(path))
    }
}

pub(super) fn rules(project: &Project, dir: &str) -> Result<Gitignore> {
    let path = if dir.is_empty() {
        ".gitignore".to_owned()
    } else {
        format!("{dir}/.gitignore")
    };
    let mut builder = GitignoreBuilder::new(dir);
    let text = project.read(&path)?;
    if text.len() > 128 * 1024 {
        return Err("忽略规则过大".into());
    }
    for line in text.lines() {
        builder.add_line(None, line).map_err(error)?;
    }
    builder.build().map_err(error)
}

pub(super) fn rank(path: &str, query: &str, recent: &[String]) -> Option<(u8, usize, usize)> {
    let lower = path.to_lowercase();
    let name = lower.rsplit('/').next()?;
    let fuzzy = |candidate: &str| {
        let mut chars = candidate.chars();
        query.chars().all(|needle| chars.any(|ch| ch == needle))
    };
    let score = if name == query {
        0
    } else if name.starts_with(query) {
        1
    } else if name.contains(query) {
        2
    } else if fuzzy(name) {
        3
    } else if lower.contains(query) {
        4
    } else if fuzzy(&lower) {
        5
    } else {
        return None;
    };
    Some((
        score,
        recent
            .iter()
            .position(|item| item == path)
            .unwrap_or(usize::MAX),
        path.len(),
    ))
}

pub(super) fn hit(
    path: &str,
    line: &str,
    number: usize,
    found: regex::Match<'_>,
    column: usize,
) -> Value {
    let start = line[..found.start()]
        .char_indices()
        .rev()
        .nth(39)
        .map_or(0, |(pos, _)| pos);
    let prefix = &line[start..found.start()];
    let snippet = line[start..].chars().take(160).collect::<String>();
    json!({"path":path,"folder":false,"line":number,"column":column,"snippet":snippet,
        "offset":prefix.encode_utf16().count(),"length":found.as_str().encode_utf16().count()})
}
