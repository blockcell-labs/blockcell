use super::*;

pub type GraphFactory = Arc<dyn Fn(&Paths) -> Result<KnowledgeGraphHandle> + Send + Sync>;

pub struct KnowledgeRequest<'a> {
    pub paths: &'a Paths,
    pub query: &'a str,
    pub limit: usize,
    pub session_key: Option<&'a str>,
    pub skill_summary: Option<&'a str>,
    pub snapshot: Option<(Option<&'a str>, Option<&'a str>)>,
    pub index: Option<&'a OpenKnowledgeIndex<'a>>,
    pub files: Option<&'a dyn FileMemoryAccessOps>,
    pub store: Option<&'a MemoryStoreHandle>,
    pub graph: Option<&'a GraphFactory>,
    canonical: OnceCell<Result<Vec<RetrievedItem>>>,
}

impl<'a> KnowledgeRequest<'a> {
    pub fn new(paths: &'a Paths, query: &'a str, limit: usize) -> Self {
        Self {
            paths,
            query,
            limit,
            session_key: None,
            skill_summary: None,
            snapshot: None,
            index: None,
            files: None,
            store: None,
            graph: None,
            canonical: OnceCell::new(),
        }
    }

    fn canonical(&self, source: RetrievalSource) -> Result<Vec<String>> {
        if let Some((profile, knowledge)) = self.snapshot {
            let text = if source == RetrievalSource::UserProfile {
                profile
            } else {
                knowledge
            };
            return Ok(relevant_text_chunks(text.unwrap_or_default(), self.query));
        }
        let rows = self
            .canonical
            .get_or_init(|| {
                let open = self
                    .index
                    .ok_or_else(|| Error::Storage("No knowledge index".into()))?;
                let index = open(self.paths)?;
                index.rebuild_from_files(self.paths)?;
                Ok(index
                    .search(self.query, self.limit.saturating_mul(4))?
                    .into_iter()
                    .map(|entry| {
                        let kind = if entry.file == "USER.md" {
                            RetrievalSource::UserProfile
                        } else {
                            RetrievalSource::CanonicalKnowledge
                        };
                        RetrievedItem::new(kind, entry.content)
                    })
                    .collect())
            })
            .as_ref()
            .map_err(|_| Error::Storage("Knowledge index unavailable".into()))?;
        Ok(rows
            .iter()
            .filter(|row| row.source == source)
            .map(|row| row.content.clone())
            .collect())
    }
}

pub trait KnowledgeSource: Send + Sync {
    fn id(&self) -> &'static str;
    fn search(&self, request: &KnowledgeRequest<'_>) -> Result<Vec<String>>;
    fn kind(&self) -> RetrievalSource {
        RetrievalSource::Custom(self.id())
    }
}

impl KnowledgeSource for RetrievalSource {
    fn id(&self) -> &'static str {
        self.label()
    }
    fn kind(&self) -> RetrievalSource {
        *self
    }

    fn search(&self, request: &KnowledgeRequest<'_>) -> Result<Vec<String>> {
        let session = request.session_key.filter(|key| !key.trim().is_empty());
        match *self {
            Self::UserProfile | Self::CanonicalKnowledge => request.canonical(*self),
            Self::Session => {
                let (Some(key), Some(files)) = (session, request.files) else {
                    return Ok(vec![]);
                };
                let mut chunks = vec![];
                for target in [MemoryFileTarget::User, MemoryFileTarget::Memory] {
                    if let Ok(Some(text)) = files.read_session(key, target) {
                        chunks.extend(relevant_text_chunks(&text, request.query));
                    }
                }
                Ok(chunks)
            }
            Self::ShortTerm => {
                let (Some(key), Some(store)) = (session, request.store) else {
                    return Ok(vec![]);
                };
                let rows = store.query_json(json!({"query":request.query,"session_key":key,"scope":"short_term","top_k":request.limit.min(50),"include_deleted":false}))?;
                Ok(rows
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|row| {
                        let item = row.get("item").unwrap_or(row);
                        item.get("content")?.as_str().map(str::to_owned)
                    })
                    .collect())
            }
            Self::SkillIndex => Ok(relevant_text_chunks(
                request.skill_summary.unwrap_or_default(),
                request.query,
            )),
            Self::KnowledgeGraph => match request.graph {
                Some(open) => open(request.paths)?.search(request.query, request.limit),
                None => Ok(vec![]),
            },
            Self::Custom(_) => Err(Error::Config(
                "Custom knowledge sources require an implementation".into(),
            )),
        }
    }
}

#[derive(Clone)]
pub struct SourceRegistry(HashMap<&'static str, Arc<dyn KnowledgeSource>>);

impl Default for SourceRegistry {
    fn default() -> Self {
        use RetrievalSource::*;
        Self(
            [
                UserProfile,
                CanonicalKnowledge,
                Session,
                ShortTerm,
                SkillIndex,
                KnowledgeGraph,
            ]
            .into_iter()
            .map(|kind| (kind.label(), Arc::new(kind) as Arc<dyn KnowledgeSource>))
            .collect(),
        )
    }
}

impl SourceRegistry {
    pub fn register(&mut self, source: Arc<dyn KnowledgeSource>) -> Result<()> {
        let id = source.id();
        if id.is_empty()
            || !id
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
            || self.0.contains_key(id)
        {
            return Err(Error::Config(format!(
                "Invalid or duplicate knowledge source: {id}"
            )));
        }
        self.0.insert(id, source);
        Ok(())
    }

    pub fn select(&self, ids: &[&str]) -> Result<RetrievalOrchestrator> {
        let mut seen = HashSet::new();
        let mut sources = Vec::new();
        for &id in ids {
            if !seen.insert(id) {
                return Err(Error::Config(format!("Duplicate knowledge source: {id}")));
            }
            sources.push(
                self.0
                    .get(id)
                    .ok_or_else(|| Error::Config(format!("Unknown knowledge source: {id}")))?
                    .clone(),
            );
        }
        Ok(RetrievalOrchestrator { sources })
    }
}
