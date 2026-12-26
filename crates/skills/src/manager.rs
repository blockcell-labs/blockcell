use crate::service::{EvolutionService, EvolutionServiceConfig};
use crate::versioning::{VersionManager, VersionSource};
use blockcell_core::{Error, Paths, Result};
use blockcell_runtime_api::skills::SkillToolSnapshot;
use chrono::Utc;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use tracing::{debug, info, warn};

mod markdown;
mod resources;
use markdown::{
    concise_markdown_excerpt, extract_markdown_links, extract_section_by_anchor, find_section,
    is_link_only_line, is_local_markdown_target, join_markdown_parts, parse_markdown_sections,
    resolve_markdown_path, split_markdown_target, MarkdownSection,
};
pub use resources::{discover_skills, load_skill_meta, SkillResource};

pub use blockcell_runtime_api::skills::{SkillCard, SkillSource};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkillMeta {
    #[serde(
        default,
        deserialize_with = "metadata_version",
        skip_serializing_if = "Option::is_none"
    )]
    pub version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<String>,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub requires: SkillRequires,
    #[serde(default)]
    pub permissions: Vec<String>,
    #[serde(default)]
    pub always: bool,
    /// Explicit tools this skill may use when activated.
    #[serde(default)]
    pub tools: Vec<String>,
    /// Legacy compatibility field. Older skills stored visible tools here.
    /// New skills should use `tools`.
    #[serde(default)]
    pub capabilities: Vec<String>,
    /// Output format hint (e.g. "markdown", "json", "table").
    #[serde(default)]
    pub output_format: Option<String>,
    /// Fallback strategy when the skill fails.
    #[serde(default)]
    pub fallback: Option<SkillFallback>,
    /// 由模型学习生成（Ghost Learning / skill_manage），其指令的信任级别低于系统策略。
    #[serde(default)]
    pub learned: bool,

    // --- OpenClaw 兼容字段 ---
    /// 技能来源（程序设置，不从 YAML 反序列化）
    #[serde(skip)]
    pub source: SkillSource,
    #[serde(skip)]
    pub implicit_standard_tools: bool,
    #[serde(skip)]
    pub coding_reference: bool,
    /// 显示图标 (OpenClaw emoji)
    #[serde(default)]
    pub emoji: Option<String>,
    /// 支持的操作系统列表 (OpenClaw: "darwin", "linux", "win32")
    #[serde(default)]
    pub os: Option<Vec<String>>,
    /// 用户是否可直接调用（默认 true）
    #[serde(default = "default_true")]
    pub user_invocable: bool,
    /// 是否禁止模型自动调用（默认 false）
    #[serde(default)]
    pub disable_model_invocation: bool,
    /// OpenClaw 斜杠命令定义
    #[serde(default)]
    pub commands: Vec<SkillCommandSpec>,
    /// OpenClaw 安装规格
    #[serde(default)]
    pub install: Vec<SkillInstallSpec>,
}

impl Default for SkillMeta {
    fn default() -> Self {
        Self {
            version: None,
            updated_at: None,
            name: String::new(),
            description: String::new(),
            requires: SkillRequires::default(),
            permissions: Vec::new(),
            always: false,
            tools: Vec::new(),
            capabilities: Vec::new(),
            output_format: None,
            fallback: None,
            learned: false,
            source: SkillSource::BlockCell,
            implicit_standard_tools: false,
            coding_reference: false,
            emoji: None,
            os: None,
            user_invocable: true,
            disable_model_invocation: false,
            commands: Vec::new(),
            install: Vec::new(),
        }
    }
}

pub(crate) fn metadata_version<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> std::result::Result<Option<String>, D::Error> {
    Ok(match serde_json::Value::deserialize(deserializer)? {
        serde_json::Value::String(value) if !value.trim().is_empty() => {
            Some(value.trim().to_owned())
        }
        serde_json::Value::Number(number) => Some(number.to_string()),
        _ => None,
    })
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SkillRequires {
    #[serde(default)]
    pub tools: Vec<String>,
    #[serde(default)]
    pub bins: Vec<String>,
    #[serde(default)]
    pub env: Vec<String>,
    /// OpenClaw: 任一存在即可的二进制程序
    #[serde(default)]
    pub any_bins: Vec<String>,
    /// OpenClaw: 必需的配置路径
    #[serde(default)]
    pub config: Vec<String>,
}

/// OpenClaw 斜杠命令定义
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkillCommandSpec {
    pub name: String,
    pub skill_name: String,
    pub description: String,
    #[serde(default)]
    pub dispatch: Option<SkillCommandDispatch>,
    #[serde(default)]
    pub prompt_template: Option<String>,
}

/// OpenClaw 命令分发配置
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkillCommandDispatch {
    pub kind: String,
    pub tool_name: String,
    #[serde(default)]
    pub arg_mode: Option<String>,
}

/// OpenClaw 安装规格
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SkillInstallSpec {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub bins: Vec<String>,
    #[serde(default)]
    pub os: Option<Vec<String>>,
    #[serde(default)]
    pub formula: Option<String>,
    #[serde(default)]
    pub package: Option<String>,
    #[serde(default)]
    pub module: Option<String>,
    #[serde(default)]
    pub url: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkillFallback {
    /// Strategy: "degrade" (use simpler approach), "skip" (inform user), "alternative" (use another skill).
    #[serde(default = "default_fallback_strategy")]
    pub strategy: String,
    /// Message to show user on fallback.
    #[serde(default)]
    pub message: Option<String>,
    /// Alternative skill name to try.
    #[serde(default)]
    pub alternative_skill: Option<String>,
}

fn default_fallback_strategy() -> String {
    "degrade".to_string()
}

impl SkillMeta {
    pub fn effective_tools(&self) -> Vec<String> {
        if !self.tools.is_empty() {
            self.tools.clone()
        } else {
            self.capabilities.clone()
        }
    }
}

#[derive(Debug, Clone)]
struct SkillDocCache {
    root_md: String,
    linked_docs: HashMap<PathBuf, String>,
    linked_sections: HashMap<String, String>,
    prompt_bundle: String,
    planning_bundle: String,
    summary_bundle: String,
}

impl SkillDocCache {
    fn load(skill_dir: &Path) -> Result<Option<Self>> {
        let root_path = skill_dir.join("SKILL.md");
        if !root_path.exists() {
            return Ok(None);
        }

        let root_md = std::fs::read_to_string(&root_path)?;
        let sections = parse_markdown_sections(&root_md);
        let has_reserved_sections = ["shared", "prompt", "planning", "summary"]
            .iter()
            .any(|anchor| find_section(&sections, anchor).is_some());

        let mut cache = Self {
            root_md: root_md.clone(),
            linked_docs: HashMap::new(),
            linked_sections: HashMap::new(),
            prompt_bundle: String::new(),
            planning_bundle: String::new(),
            summary_bundle: String::new(),
        };

        if !has_reserved_sections {
            let fallback = root_md.trim().to_string();
            cache.prompt_bundle = fallback.clone();
            cache.planning_bundle = fallback.clone();
            cache.summary_bundle = fallback;
            return Ok(Some(cache));
        }

        let shared = cache
            .compile_root_section(skill_dir, &root_md, &sections, "shared")?
            .unwrap_or_default();
        let prompt = cache
            .compile_root_section(skill_dir, &root_md, &sections, "prompt")?
            .unwrap_or_default();
        let planning = cache
            .compile_root_section(skill_dir, &root_md, &sections, "planning")?
            .unwrap_or_default();
        let summary = cache
            .compile_root_section(skill_dir, &root_md, &sections, "summary")?
            .unwrap_or_default();

        cache.prompt_bundle = join_markdown_parts(&[shared.as_str(), prompt.as_str()]);
        cache.planning_bundle = join_markdown_parts(&[shared.as_str(), planning.as_str()]);
        cache.summary_bundle = join_markdown_parts(&[shared.as_str(), summary.as_str()]);

        Ok(Some(cache))
    }

    fn compile_root_section(
        &mut self,
        skill_dir: &Path,
        root_md: &str,
        sections: &[MarkdownSection],
        anchor: &str,
    ) -> Result<Option<String>> {
        let Some(section) = find_section(sections, anchor) else {
            return Ok(None);
        };
        let raw_section = &root_md[section.start..section.end];
        let expanded = self.expand_root_links(skill_dir, raw_section)?;
        Ok(Some(expanded.trim().to_string()))
    }

    fn expand_root_links(&mut self, skill_dir: &Path, text: &str) -> Result<String> {
        let mut output = String::new();

        for line in text.split_inclusive('\n') {
            let local_links = extract_markdown_links(line)
                .into_iter()
                .filter(|link| is_local_markdown_target(&link.target))
                .collect::<Vec<_>>();

            if local_links.is_empty() {
                output.push_str(line);
                continue;
            }

            if local_links.len() == 1 && is_link_only_line(line, &local_links[0]) {
                let included = self.resolve_link_target(skill_dir, &local_links[0].target)?;
                if !included.is_empty() {
                    output.push_str(&included);
                    if !included.ends_with('\n') {
                        output.push('\n');
                    }
                }
                continue;
            }

            let mut last = 0usize;
            for link in local_links {
                output.push_str(&line[last..link.start]);
                output.push_str(&self.resolve_link_target(skill_dir, &link.target)?);
                last = link.end;
            }
            output.push_str(&line[last..]);
        }

        Ok(output)
    }

    fn resolve_link_target(&mut self, skill_dir: &Path, target: &str) -> Result<String> {
        let Some((relative_path, section_anchor)) = split_markdown_target(target) else {
            return Ok(target.to_string());
        };
        let canonical_path = resolve_markdown_path(skill_dir, relative_path)?;
        let doc_text = if let Some(existing) = self.linked_docs.get(&canonical_path) {
            existing.clone()
        } else {
            let content = std::fs::read_to_string(&canonical_path)?;
            self.linked_docs
                .insert(canonical_path.clone(), content.clone());
            content
        };

        if let Some(anchor) = section_anchor {
            let index_key = format!("{}#{}", canonical_path.display(), anchor);
            if let Some(existing) = self.linked_sections.get(&index_key) {
                return Ok(existing.clone());
            }

            let extracted = extract_section_by_anchor(&doc_text, anchor).ok_or_else(|| {
                blockcell_core::Error::Skill(format!(
                    "Skill markdown section '{}' not found in {}",
                    anchor,
                    canonical_path.display()
                ))
            })?;
            self.linked_sections.insert(index_key, extracted.clone());
            Ok(extracted)
        } else {
            Ok(doc_text)
        }
    }
}

fn skill_supports_local_exec(skill: &Skill, _manual: &str) -> bool {
    if skill.meta.source == SkillSource::Standard {
        return false;
    }
    if skill.path.join("SKILL.py").exists() || skill.path.join("SKILL.rhai").exists() {
        return true;
    }

    if skill_dir_contains_local_script(&skill.path) {
        return true;
    }

    false
}

fn skill_dir_contains_local_script(dir: &Path) -> bool {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return false;
    };

    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if file_type.is_symlink() {
            continue;
        }
        if file_type.is_dir() {
            if skill_dir_contains_local_script(&path) {
                return true;
            }
            continue;
        }

        if path
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| matches!(ext, "py" | "sh" | "php" | "js" | "ts" | "rb"))
        {
            return true;
        }
    }

    false
}

fn skill_local_exec_entrypoints(skill: &Skill) -> Vec<String> {
    let mut entrypoints = Vec::new();

    for candidate in ["SKILL.py", "SKILL.rhai"] {
        if skill.path.join(candidate).exists() {
            entrypoints.push(candidate.to_string());
        }
    }

    for directory in ["scripts", "bin"] {
        if skill_dir_contains_local_script(&skill.path.join(directory)) {
            entrypoints.push(format!("{}/", directory));
        }
    }

    let Ok(entries) = std::fs::read_dir(&skill.path) else {
        entrypoints.sort();
        entrypoints.dedup();
        return entrypoints;
    };

    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }

        let file_name = path
            .file_name()
            .and_then(|value| value.to_str())
            .unwrap_or("");
        if matches!(
            file_name,
            "SKILL.md" | "SKILL.py" | "SKILL.rhai" | "meta.yaml" | "meta.json" | "CHANGELOG.md"
        ) {
            continue;
        }

        let ext_ok = path
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| matches!(ext, "py" | "sh" | "php" | "js" | "ts" | "rb"));
        let no_ext_exec = path.extension().is_none() && looks_executable(&path);
        if ext_ok || no_ext_exec {
            if let Ok(rel_path) = path.strip_prefix(&skill.path) {
                entrypoints.push(rel_path.display().to_string());
            }
        }
    }

    entrypoints.sort();
    entrypoints.dedup();
    entrypoints
}

fn skill_execution_layout(skill: &Skill, manual: &str) -> String {
    let has_rhai = skill.path.join("SKILL.rhai").exists();
    let supports_local_exec = skill_supports_local_exec(skill, manual);

    match (has_rhai, supports_local_exec) {
        (true, true) => "RhaiOrchestration + LocalScript".to_string(),
        (true, false) => "RhaiOrchestration".to_string(),
        (false, true) => "PromptTool + LocalScript".to_string(),
        (false, false) => "PromptTool".to_string(),
    }
}

#[cfg(unix)]
fn looks_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;

    std::fs::metadata(path)
        .map(|metadata| metadata.permissions().mode() & 0o111 != 0)
        .unwrap_or(false)
}

#[cfg(not(unix))]
fn looks_executable(_path: &Path) -> bool {
    false
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillPromptSnapshot {
    version: u32,
    generated_at: String,
    skills: Vec<SkillPromptSnapshotEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillPromptSnapshotEntry {
    name: String,
    description: String,
    source: SkillSource,
    available: bool,
    path: String,
    prompt_bundle: String,
    summary_bundle: String,
    tools: Vec<String>,
}

/// Internal storage and implementation directories never contain installed skills.
/// Shared by runtime discovery, the catalog, and workspace management lookup.
pub fn is_internal_skill_directory_name(name: &str) -> bool {
    name.starts_with('.') || matches!(name, "__pycache__" | "node_modules")
}

const SKILLS_PROMPT_SNAPSHOT_FILE: &str = ".skills_prompt_snapshot.json";

#[derive(Debug, Clone)]
pub struct Skill {
    pub name: String,
    pub path: PathBuf,
    pub meta: SkillMeta,
    pub available: bool,
    pub unavailable_reason: Option<String>,
    pub current_version: Option<String>,
    /// Root SKILL.md and compiled phase bundles cached at load time.
    cached_docs: Option<SkillDocCache>,
    /// OpenClaw skill 解析后的 prompt 正文（已替换 {baseDir}）。
    /// BlockCell 原生 skill 此字段为 None，使用 cached_docs。
    prompt_override: Option<String>,
}

impl Skill {
    /// Check if this skill has a SKILL.rhai orchestration script.
    pub fn has_rhai(&self) -> bool {
        self.path.join("SKILL.rhai").exists()
    }

    /// Check if this skill has a SKILL.md prompt file.
    pub fn has_md(&self) -> bool {
        self.path.join("SKILL.md").exists()
    }

    /// Return the SKILL.md content, using the in-memory cache populated at load time.
    pub fn load_md(&self) -> Option<String> {
        if let Some(cached_docs) = &self.cached_docs {
            return Some(cached_docs.root_md.clone());
        }
        // Fallback: read from disk (e.g. if skill was constructed outside SkillManager)
        let md_path = self.path.join("SKILL.md");
        std::fs::read_to_string(md_path).ok()
    }

    pub fn load_prompt_bundle(&self) -> Option<String> {
        // OpenClaw skill 使用 prompt_override
        if let Some(ref override_md) = self.prompt_override {
            return Some(override_md.clone());
        }
        self.cached_docs
            .as_ref()
            .map(|cached_docs| cached_docs.prompt_bundle.clone())
            .or_else(|| self.load_md())
    }

    pub fn load_planning_bundle(&self) -> Option<String> {
        if let Some(ref override_md) = self.prompt_override {
            return Some(override_md.clone());
        }
        self.cached_docs
            .as_ref()
            .map(|cached_docs| cached_docs.planning_bundle.clone())
            .or_else(|| self.load_md())
    }

    pub fn load_summary_bundle(&self) -> Option<String> {
        if let Some(ref override_md) = self.prompt_override {
            return Some(override_md.clone());
        }
        self.cached_docs
            .as_ref()
            .map(|cached_docs| cached_docs.summary_bundle.clone())
            .or_else(|| self.load_md())
    }

    /// Load the SKILL.rhai script content.
    pub fn load_rhai(&self) -> Option<String> {
        let rhai_path = self.path.join("SKILL.rhai");
        std::fs::read_to_string(rhai_path).ok()
    }

    /// Get the tests directory path.
    pub fn tests_dir(&self) -> PathBuf {
        self.path.join("tests")
    }

    /// Load test fixtures from the tests/ directory.
    pub fn load_test_fixtures(&self) -> Vec<SkillTestFixture> {
        let tests_dir = self.tests_dir();
        if !tests_dir.exists() {
            return vec![];
        }
        let mut fixtures = Vec::new();
        if let Ok(entries) = std::fs::read_dir(&tests_dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().is_some_and(|e| e == "json") {
                    if let Ok(content) = std::fs::read_to_string(&path) {
                        if let Ok(fixture) = serde_json::from_str::<SkillTestFixture>(&content) {
                            fixtures.push(fixture);
                        }
                    }
                }
            }
        }
        fixtures
    }
}

/// A test fixture for shadow testing a skill.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkillTestFixture {
    /// Test case name.
    pub name: String,
    /// Simulated user input.
    pub input: String,
    /// Expected output (substring match or JSON schema).
    #[serde(default)]
    pub expected_output: Option<String>,
    /// Expected tool calls (in order).
    #[serde(default)]
    pub expected_tools: Vec<String>,
    /// Context variables to inject into Rhai scope.
    #[serde(default)]
    pub context: serde_json::Value,
    /// Optional tool parameters used by some fixtures.
    #[serde(default)]
    pub params: serde_json::Value,
    /// Optional constraint hints used by some fixtures.
    #[serde(default)]
    pub constraints: serde_json::Value,
}

// ---------------------------------------------------------------------------
// OpenClaw 兼容：格式检测与可用性检查
// ---------------------------------------------------------------------------

/// Escape text for inclusion in an XML text node / attribute value.
///
/// Skill names and descriptions come from disk (possibly model-generated); a
/// raw `<`/`&` would corrupt the prompt fragment built by `get_summary_xml`.
fn escape_xml(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

/// Read a skill metadata file with a hard size limit.
///
/// `meta.yaml`/`meta.json` are tiny by contract; an oversized or corrupted
/// file must fail loudly rather than being slurped into memory.
fn read_meta_bounded(path: &Path, max_bytes: u64) -> Result<String> {
    let size = std::fs::metadata(path)?.len();
    if size > max_bytes {
        return Err(Error::Other(format!(
            "{} exceeds {} byte limit (size: {})",
            path.display(),
            max_bytes,
            size
        )));
    }
    Ok(std::fs::read_to_string(path)?)
}

/// 检测技能目录的格式来源。
///
/// 优先级规则：
/// 1. 有 meta.yaml 或 meta.json → BlockCell（优先，避免误判）
/// 2. SKILL.md 以 "---" 开头 → OpenClaw
/// 3. 默认 → BlockCell
fn detect_skill_format(skill_dir: &Path) -> SkillSource {
    // 优先检查 BlockCell 标志文件
    if skill_dir.join("meta.yaml").exists() || skill_dir.join("meta.json").exists() {
        return SkillSource::BlockCell;
    }

    // 检查 SKILL.md 是否使用 YAML frontmatter
    let skill_md = skill_dir.join("SKILL.md");
    if skill_md.exists() {
        if let Ok(file) = std::fs::File::open(&skill_md) {
            use std::io::Read;
            let mut buf = [0u8; 16];
            let mut reader = std::io::BufReader::new(file);
            if let Ok(n) = reader.read(&mut buf) {
                let prefix = &buf[..n];
                // 支持 UTF-8 BOM（\xEF\xBB\xBF）
                let prefix = prefix.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(prefix);
                if prefix.starts_with(b"---\n") || prefix.starts_with(b"---\r\n") {
                    if !is_gbrain_skill_dir(skill_dir)
                        && std::fs::metadata(&skill_md).is_ok_and(|m| m.len() <= 256 * 1024)
                        && std::fs::read_to_string(&skill_md).is_ok_and(|content| {
                            crate::openclaw_parser::is_standard_skill(&content)
                        })
                    {
                        return SkillSource::Standard;
                    }
                    return SkillSource::OpenClaw;
                }
            }
        }
    }

    SkillSource::BlockCell
}

fn is_gbrain_skill_dir(skill_dir: &Path) -> bool {
    let Some(root) = skill_dir.parent() else {
        return false;
    };
    let manifest_path = root.join("manifest.json");
    if manifest_path.is_symlink() {
        return false;
    }
    let Ok(content) = read_meta_bounded(&manifest_path, 256 * 1024) else {
        return false;
    };
    let Ok(manifest) = serde_json::from_str::<serde_json::Value>(&content) else {
        return false;
    };
    manifest
        .get("conformance_version")
        .and_then(|value| value.as_str())
        .is_some_and(|value| value == "gbrain-rs")
}

/// OpenClaw 专用可用性检查。
///
/// 检查 bins、any_bins、env、config 路径。
/// 返回 (available, reason) 与现有 check_availability 签名一致。
fn check_openclaw_availability(meta: &SkillMeta) -> (bool, Option<String>) {
    // 检查必需的 bins
    for bin in &meta.requires.bins {
        if which::which(bin).is_err() {
            return (false, Some(format!("Missing binary: {}", bin)));
        }
    }

    // 检查 any_bins (任一存在即可)
    if !meta.requires.any_bins.is_empty() {
        let any_found = meta
            .requires
            .any_bins
            .iter()
            .any(|bin| which::which(bin).is_ok());
        if !any_found {
            return (
                false,
                Some(format!(
                    "Missing any of: {}",
                    meta.requires.any_bins.join(", ")
                )),
            );
        }
    }

    // 检查必需的环境变量
    for env_var in &meta.requires.env {
        if std::env::var(env_var).is_err() {
            return (false, Some(format!("Missing env var: {}", env_var)));
        }
    }

    // 检查 config 路径
    for config_path in &meta.requires.config {
        let expanded = shellexpand::tilde(config_path);
        if !Path::new(expanded.as_ref()).exists() {
            return (false, Some(format!("Missing config: {}", config_path)));
        }
    }

    (true, None)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Dependency {
    Available,
    Disabled,
    NotGranted,
    MissingMcp,
    Missing,
}

impl Dependency {
    fn blocked(self) -> bool {
        matches!(self, Self::Disabled | Self::NotGranted | Self::MissingMcp)
    }
}

fn dependency_state(
    snapshot: &SkillToolSnapshot,
    capabilities: &HashSet<String>,
    name: &str,
) -> Dependency {
    if snapshot.disabled.contains(name) {
        Dependency::Disabled
    } else if snapshot.available.contains(name) {
        Dependency::Available
    } else if snapshot.known.contains(name) {
        Dependency::NotGranted
    } else if name.contains("__") {
        Dependency::MissingMcp
    } else if capabilities.contains(name) {
        Dependency::Available
    } else {
        Dependency::Missing
    }
}

#[derive(Clone)]
pub struct SkillManager {
    skills: HashMap<String, Skill>,
    version_manager: Option<VersionManager>,
    evolution_service: Option<EvolutionService>,
    tools: Option<SkillToolSnapshot>,
    available_capabilities: std::collections::HashSet<String>,
    /// 是否启用 OpenClaw skill 兼容加载
    openclaw_skill_enabled: bool,
}

impl SkillManager {
    pub fn new() -> Self {
        Self {
            skills: HashMap::new(),
            version_manager: None,
            evolution_service: None,
            tools: None,
            available_capabilities: std::collections::HashSet::new(),
            openclaw_skill_enabled: false,
        }
    }

    /// 设置是否启用 OpenClaw skill 兼容加载
    pub fn set_openclaw_skill_enabled(&mut self, enabled: bool) {
        self.openclaw_skill_enabled = enabled;
    }

    /// 检查指定技能是否为 OpenClaw 来源
    pub fn is_openclaw_skill(&self, name: &str) -> bool {
        self.skills
            .get(name)
            .map(|s| s.meta.source == SkillSource::OpenClaw)
            .unwrap_or(false)
    }

    /// 检查指定工具名是否属于某个 OpenClaw 技能（技能名或其工具列表中包含该名称）
    pub fn is_tool_from_openclaw(&self, tool_name: &str) -> bool {
        if self.is_openclaw_skill(tool_name) {
            return true;
        }
        self.skills.values().any(|s| {
            s.meta.source == SkillSource::OpenClaw && s.meta.tools.iter().any(|t| t == tool_name)
        })
    }

    pub fn sync_skill_tools(&mut self, snapshot: SkillToolSnapshot) -> bool {
        if self.tools.as_ref() == Some(&snapshot) {
            return false;
        }
        if let Some(service) = &self.evolution_service {
            service.sync_tool_names(&snapshot);
        }
        self.tools = Some(snapshot);
        self.refresh_dependencies();
        true
    }

    pub fn sync_capabilities(&mut self, capability_ids: Vec<String>) -> bool {
        let updated = capability_ids.into_iter().collect::<HashSet<_>>();
        if self.available_capabilities != updated {
            self.available_capabilities = updated;
            self.refresh_dependencies();
            return true;
        }
        false
    }

    fn refresh_dependencies(&mut self) {
        for skill in self.skills.values_mut() {
            (skill.available, skill.unavailable_reason) = Self::check_availability(
                &skill.meta,
                self.tools.as_ref(),
                &self.available_capabilities,
            );
        }
    }

    pub fn get_missing_capabilities(&self) -> Vec<(String, String)> {
        let Some(snapshot) = &self.tools else {
            return Vec::new();
        };
        let mut missing = Vec::new();
        for skill in self.skills.values().filter(|skill| !skill.available) {
            if !check_openclaw_availability(&skill.meta).0 {
                continue;
            }
            let state = |name: &str| dependency_state(snapshot, &self.available_capabilities, name);
            let required = &skill.meta.requires.tools;
            if required.iter().any(|name| state(name).blocked()) {
                continue;
            }
            let choices = skill.meta.effective_tools();
            let needs_choice = !choices.is_empty()
                && !choices
                    .iter()
                    .any(|name| state(name) == Dependency::Available);
            if needs_choice && choices.iter().all(|name| state(name).blocked()) {
                continue;
            }
            for name in required
                .iter()
                .chain(choices.iter().filter(|_| needs_choice))
            {
                if state(name) == Dependency::Missing {
                    missing.push((skill.name.clone(), name.clone()));
                }
            }
        }
        missing.sort();
        missing.dedup();
        missing
    }

    pub fn with_versioning(mut self, skills_dir: PathBuf) -> Self {
        self.version_manager = Some(VersionManager::new(skills_dir));
        self
    }

    pub fn with_evolution(mut self, skills_dir: PathBuf, config: EvolutionServiceConfig) -> Self {
        let service = EvolutionService::new(skills_dir, config);
        if let Some(snapshot) = &self.tools {
            service.sync_tool_names(snapshot);
        }
        self.evolution_service = Some(service);
        self
    }

    pub fn evolution_service(&self) -> Option<&EvolutionService> {
        self.evolution_service.as_ref()
    }

    pub fn evolution_service_mut(&mut self) -> Option<&mut EvolutionService> {
        self.evolution_service.as_mut()
    }

    pub fn load_from_paths(&mut self, paths: &Paths) -> Result<()> {
        self.discover_from_paths(paths)?;
        self.write_prompt_snapshot(paths)
    }

    pub fn discover_from_paths(&mut self, paths: &Paths) -> Result<()> {
        // Load built-in skills first (lower priority)
        let builtin_dir = paths.builtin_skills_dir();
        if builtin_dir.try_exists()? {
            debug!(path = %builtin_dir.display(), "Loading built-in skills");
            self.scan_directory_with_priority(&builtin_dir, false)?;
        }

        // Load workspace skills (higher priority, can override built-in)
        let workspace_dir = paths.skills_dir();
        if workspace_dir.try_exists()? {
            debug!(path = %workspace_dir.display(), "Loading workspace skills");
            self.scan_directory_with_priority(&workspace_dir, true)?;
        }

        Ok(())
    }

    /// Re-scan skill directories and pick up any newly created or modified skills.
    /// Returns the names of newly discovered skills (not previously loaded).
    pub fn reload_skills(&mut self, paths: &Paths) -> Result<Vec<String>> {
        self.reload_skills_with(|manager| manager.load_from_paths(paths))
    }

    fn reload_skills_with(
        &mut self,
        load: impl FnOnce(&mut Self) -> Result<()>,
    ) -> Result<Vec<String>> {
        let before: std::collections::HashSet<String> = self.skills.keys().cloned().collect();
        let previous_skills = std::mem::take(&mut self.skills);
        if let Err(error) = load(self) {
            self.skills = previous_skills;
            return Err(error);
        }
        let new_skills: Vec<String> = self
            .skills
            .keys()
            .filter(|k| !before.contains(*k))
            .cloned()
            .collect();
        if !new_skills.is_empty() {
            info!(new_skills = ?new_skills, "Hot-reloaded new skills");
        }
        Ok(new_skills)
    }

    /// Invalidate the doc cache for a specific skill after evolution deployment.
    /// This ensures the next access reads fresh SKILL.md content from disk.
    pub fn invalidate_skill_cache(&mut self, skill_name: &str) {
        if let Some(skill) = self.skills.get_mut(skill_name) {
            skill.cached_docs = None;
            debug!(skill = %skill_name, "Invalidated doc cache for skill after evolution deploy");
        }
    }

    pub fn invalidate_prompt_snapshot(paths: &Paths) -> Result<()> {
        let snapshot_path = paths.skills_dir().join(SKILLS_PROMPT_SNAPSHOT_FILE);
        if snapshot_path.exists() {
            std::fs::remove_file(snapshot_path)?;
        }
        Ok(())
    }

    fn write_prompt_snapshot(&self, paths: &Paths) -> Result<()> {
        self.write_prompt_snapshot_with(paths, |temporary, target| {
            std::fs::rename(temporary, target)
        })
    }

    fn write_prompt_snapshot_with(
        &self,
        paths: &Paths,
        publish: impl FnOnce(&Path, &Path) -> std::io::Result<()>,
    ) -> Result<()> {
        let skills_dir = paths.skills_dir();
        std::fs::create_dir_all(&skills_dir)?;
        let mut entries = self
            .skills
            .values()
            .map(|skill| SkillPromptSnapshotEntry {
                name: skill.name.clone(),
                description: skill.meta.description.clone(),
                source: skill.meta.source.clone(),
                available: skill.available,
                path: skill.path.display().to_string(),
                prompt_bundle: skill.load_prompt_bundle().unwrap_or_default(),
                summary_bundle: skill.load_summary_bundle().unwrap_or_default(),
                tools: skill.meta.effective_tools(),
            })
            .collect::<Vec<_>>();
        entries.sort_by(|left, right| left.name.cmp(&right.name));
        let snapshot = SkillPromptSnapshot {
            version: 1,
            generated_at: Utc::now().to_rfc3339(),
            skills: entries,
        };
        let snapshot_path = skills_dir.join(SKILLS_PROMPT_SNAPSHOT_FILE);
        let tmp_path = snapshot_path.with_extension(format!(
            "tmp-{}-{}",
            std::process::id(),
            Utc::now().timestamp_nanos_opt().unwrap_or_default()
        ));
        std::fs::write(&tmp_path, serde_json::to_string_pretty(&snapshot)?)?;
        if let Err(error) = publish(&tmp_path, &snapshot_path) {
            // Never copy onto the committed snapshot after a failed rename:
            // an interrupted copy could truncate the previous valid snapshot.
            let _ = std::fs::remove_file(&tmp_path);
            return Err(error.into());
        }
        Ok(())
    }

    fn scan_directory_with_priority(&mut self, dir: &PathBuf, is_workspace: bool) -> Result<()> {
        self.scan_directory_with_priority_using(dir, is_workspace, |directory| {
            std::fs::read_dir(directory)
        })
    }

    fn scan_directory_with_priority_using(
        &mut self,
        dir: &PathBuf,
        is_workspace: bool,
        read_dir: impl FnOnce(&PathBuf) -> std::io::Result<std::fs::ReadDir>,
    ) -> Result<()> {
        if !dir.is_dir() || dir.is_symlink() {
            return Ok(());
        }
        for (name, resource) in resources::scan_root(dir, read_dir(dir)?)? {
            if !is_workspace && self.skills.contains_key(&name) {
                continue;
            }
            match self.load_resource(resource) {
                Ok(Some(skill)) => {
                    self.skills.insert(name, skill);
                }
                Ok(None) => {}
                Err(error) => warn!(%name, %error, "Skipping invalid skill assets"),
            }
        }
        Ok(())
    }

    pub fn load_standard_skill(&self, skill_dir: &Path) -> Result<Option<Skill>> {
        if detect_skill_format(skill_dir) == SkillSource::Standard {
            self.load_skill(skill_dir)
        } else {
            Ok(None)
        }
    }

    fn load_skill(&self, skill_dir: &Path) -> Result<Option<Skill>> {
        let root = skill_dir.parent().unwrap_or(skill_dir);
        match SkillResource::read(root, skill_dir) {
            Ok(resource) => self.load_resource(resource),
            Err(error) => {
                warn!(path = %skill_dir.display(), %error, "Skipping invalid skill");
                Ok(None)
            }
        }
    }

    fn load_resource(&self, resource: SkillResource) -> Result<Option<Skill>> {
        let SkillResource {
            name,
            path,
            meta,
            prompt,
            ..
        } = resource;
        if meta.source == SkillSource::OpenClaw
            && !self.openclaw_skill_enabled
            && !is_gbrain_skill_dir(&path)
        {
            return Ok(None);
        }
        let platform = match std::env::consts::OS {
            "windows" => "win32",
            "macos" => "darwin",
            other => other,
        };
        if meta
            .os
            .as_ref()
            .is_some_and(|supported| !supported.iter().any(|os| os == platform))
        {
            return Ok(None);
        }
        let (available, unavailable_reason) =
            Self::check_availability(&meta, self.tools.as_ref(), &self.available_capabilities);
        let current_version = self
            .version_manager
            .as_ref()
            .and_then(|_| {
                let history = path.join("version_history.json");
                if history.is_symlink() {
                    return None;
                }
                let versions = VersionManager::new(path.parent()?.to_path_buf());
                versions
                    .get_current_version(path.file_name()?.to_str()?)
                    .ok()
            })
            .or_else(|| meta.version.clone());
        let cached_docs = if prompt.is_none() {
            SkillDocCache::load(&path)?
        } else {
            None
        };
        Ok(Some(Skill {
            name,
            path,
            meta,
            available,
            unavailable_reason,
            current_version,
            cached_docs,
            prompt_override: prompt,
        }))
    }

    fn check_availability(
        meta: &SkillMeta,
        snapshot: Option<&SkillToolSnapshot>,
        capabilities: &HashSet<String>,
    ) -> (bool, Option<String>) {
        let prerequisites = check_openclaw_availability(meta);
        if !prerequisites.0 {
            return prerequisites;
        }
        let Some(snapshot) = snapshot else {
            return (true, None);
        };
        let state = |name: &str| dependency_state(snapshot, capabilities, name);
        for name in &meta.requires.tools {
            let dependency = state(name);
            if dependency != Dependency::Available {
                return (false, Some(format!("{dependency:?} required tool: {name}")));
            }
        }
        let choices = meta.effective_tools();
        if !choices.is_empty()
            && !choices
                .iter()
                .any(|name| state(name) == Dependency::Available)
        {
            let reasons = choices
                .iter()
                .map(|name| format!("{name}: {:?}", state(name)))
                .collect::<Vec<_>>();
            return (false, Some(reasons.join(", ")));
        }
        (true, None)
    }

    pub fn all_skills(&self) -> Vec<&Skill> {
        let mut skills = self.skills.values().collect::<Vec<_>>();
        skills.sort_by(|left, right| left.name.cmp(&right.name));
        skills
    }

    pub fn get_summary_xml(&self) -> String {
        let mut xml = String::from("<skills>\n");

        for skill in self.skills.values() {
            xml.push_str(&format!("  <skill available=\"{}\">\n", skill.available));
            xml.push_str(&format!("    <name>{}</name>\n", escape_xml(&skill.name)));
            xml.push_str(&format!(
                "    <description>{}</description>\n",
                escape_xml(&skill.meta.description)
            ));
            xml.push_str(&format!(
                "    <location>{}/SKILL.md</location>\n",
                escape_xml(&skill.path.display().to_string())
            ));

            if !skill.available {
                if let Some(reason) = &skill.unavailable_reason {
                    xml.push_str(&format!(
                        "    <requires>{}</requires>\n",
                        escape_xml(reason)
                    ));
                }
            }

            xml.push_str("  </skill>\n");
        }

        xml.push_str("</skills>");
        xml
    }

    pub fn get_always_skills(&self) -> Vec<&Skill> {
        self.skills
            .values()
            .filter(|s| s.meta.always && s.available)
            .collect()
    }

    pub fn get(&self, name: &str) -> Option<&Skill> {
        self.skills.get(name)
    }

    pub fn build_skill_card(skill: &Skill) -> SkillCard {
        let cached_docs = skill
            .cached_docs
            .clone()
            .or_else(|| SkillDocCache::load(&skill.path).ok().flatten());
        let manual = cached_docs
            .as_ref()
            .map(|docs| docs.root_md.clone())
            .or_else(|| skill.load_md())
            .unwrap_or_default();
        let prompt_bundle = cached_docs
            .as_ref()
            .map(|docs| docs.prompt_bundle.clone())
            .filter(|text| !text.trim().is_empty())
            .unwrap_or_else(|| manual.clone());
        let summary_bundle = cached_docs
            .as_ref()
            .map(|docs| docs.summary_bundle.clone())
            .filter(|text| !text.trim().is_empty())
            .unwrap_or_else(|| manual.clone());
        let shared_section = extract_section_by_anchor(&manual, "shared").unwrap_or_default();
        let prompt_section = extract_section_by_anchor(&manual, "prompt").unwrap_or_default();
        let summary_section = extract_section_by_anchor(&manual, "summary").unwrap_or_default();
        let when_to_use_source =
            join_markdown_parts(&[shared_section.as_str(), prompt_section.as_str()]);
        let when_to_use = concise_markdown_excerpt(
            if when_to_use_source.trim().is_empty() {
                &prompt_bundle
            } else {
                &when_to_use_source
            },
            220,
        );
        let outputs = concise_markdown_excerpt(
            if summary_section.trim().is_empty() {
                &summary_bundle
            } else {
                &summary_section
            },
            220,
        );

        SkillCard {
            name: skill.name.clone(),
            description: skill.meta.description.clone(),
            execution_layout: skill_execution_layout(skill, &manual),
            when_to_use: if when_to_use.is_empty() {
                concise_markdown_excerpt(&manual, 220)
            } else {
                when_to_use
            },
            outputs: if outputs.is_empty() {
                skill
                    .meta
                    .output_format
                    .clone()
                    .unwrap_or_else(|| "Answer the user's request directly.".to_string())
            } else {
                outputs
            },
            allowed_tools: skill.meta.effective_tools(),
            local_exec_entrypoints: skill_local_exec_entrypoints(skill),
            supports_local_exec: skill_supports_local_exec(skill, &manual),
        }
    }

    pub fn list_enabled_skills<'a>(&'a self, disabled_skills: &HashSet<String>) -> Vec<&'a Skill> {
        self.skills
            .values()
            .filter(|s| s.available && !disabled_skills.contains(&s.name))
            .collect()
    }

    pub fn list_enabled_skill_cards(&self, disabled_skills: &HashSet<String>) -> Vec<SkillCard> {
        self.list_enabled_skills(disabled_skills)
            .into_iter()
            .filter(|skill| !skill.meta.disable_model_invocation)
            .map(Self::build_skill_card)
            .collect()
    }

    /// List all available skills.
    pub fn list_available(&self) -> Vec<&Skill> {
        self.skills.values().filter(|s| s.available).collect()
    }

    // === 版本管理方法 ===

    /// 创建技能的新版本
    pub fn create_version(
        &self,
        skill_name: &str,
        source: VersionSource,
        changelog: Option<String>,
    ) -> Result<()> {
        let vm = self.version_manager.as_ref().ok_or_else(|| {
            blockcell_core::Error::Other("Version manager not initialized".to_string())
        })?;

        vm.create_version(skill_name, source, changelog)?;
        info!(skill = %skill_name, "Created new skill version");
        Ok(())
    }

    /// 切换到指定版本
    pub fn switch_version(&self, skill_name: &str, version: &str) -> Result<()> {
        let vm = self.version_manager.as_ref().ok_or_else(|| {
            blockcell_core::Error::Other("Version manager not initialized".to_string())
        })?;

        vm.switch_to_version(skill_name, version)?;
        Ok(())
    }

    /// 回滚到上一个版本
    pub fn rollback_version(&self, skill_name: &str) -> Result<()> {
        let vm = self.version_manager.as_ref().ok_or_else(|| {
            blockcell_core::Error::Other("Version manager not initialized".to_string())
        })?;

        vm.rollback(skill_name)?;
        Ok(())
    }

    /// 列出技能的所有版本
    pub fn list_versions(&self, skill_name: &str) -> Result<Vec<crate::versioning::SkillVersion>> {
        let vm = self.version_manager.as_ref().ok_or_else(|| {
            blockcell_core::Error::Other("Version manager not initialized".to_string())
        })?;

        vm.list_versions(skill_name)
    }

    /// 清理旧版本
    pub fn cleanup_old_versions(&self, skill_name: &str, keep_count: usize) -> Result<()> {
        let vm = self.version_manager.as_ref().ok_or_else(|| {
            blockcell_core::Error::Other("Version manager not initialized".to_string())
        })?;

        vm.cleanup_old_versions(skill_name, keep_count)?;
        Ok(())
    }

    /// 比较两个版本
    pub fn diff_versions(
        &self,
        skill_name: &str,
        version1: &str,
        version2: &str,
    ) -> Result<String> {
        let vm = self.version_manager.as_ref().ok_or_else(|| {
            blockcell_core::Error::Other("Version manager not initialized".to_string())
        })?;

        vm.diff_versions(skill_name, version1, version2)
    }

    /// 导出版本
    pub fn export_version(
        &self,
        skill_name: &str,
        version: &str,
        output_path: &std::path::Path,
    ) -> Result<()> {
        let vm = self.version_manager.as_ref().ok_or_else(|| {
            blockcell_core::Error::Other("Version manager not initialized".to_string())
        })?;

        vm.export_version(skill_name, version, output_path)?;
        Ok(())
    }

    /// 导入版本
    pub fn import_version(&self, skill_name: &str, archive_path: &std::path::Path) -> Result<()> {
        let vm = self.version_manager.as_ref().ok_or_else(|| {
            blockcell_core::Error::Other("Version manager not initialized".to_string())
        })?;

        vm.import_version(skill_name, archive_path)?;
        Ok(())
    }
}

impl Default for SkillManager {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshot_publish_failure_keeps_previous_bytes_and_allows_retry() {
        let temp = tempfile::tempdir().unwrap();
        let paths = Paths::with_base(temp.path().join("state"));
        std::fs::create_dir_all(paths.managed_builtin_skills_dir()).unwrap();
        let skill = paths.skills_dir().join("selected");
        std::fs::create_dir_all(&skill).unwrap();
        std::fs::write(
            skill.join("meta.yaml"),
            "name: selected\ndescription: original metadata\n",
        )
        .unwrap();
        std::fs::write(skill.join("SKILL.md"), "SELECTED PROMPT").unwrap();
        let mut manager = SkillManager::new();
        manager.load_from_paths(&paths).unwrap();
        let snapshot = paths.skills_dir().join(SKILLS_PROMPT_SNAPSHOT_FILE);
        let before = std::fs::read(&snapshot).unwrap();
        manager.skills.get_mut("selected").unwrap().meta.description =
            "replacement metadata".into();

        // A real failed rename at the commit boundary, independent of privilege.
        let missing_parent_target = temp.path().join("absent-parent/snapshot.json");
        let mut staged = None;
        let error = manager
            .write_prompt_snapshot_with(&paths, |temporary, target| {
                assert_eq!(target, snapshot.as_path());
                assert!(temporary.is_file());
                staged = Some(temporary.to_path_buf());
                std::fs::rename(temporary, &missing_parent_target)
            })
            .unwrap_err();
        assert!(matches!(error, blockcell_core::Error::Io(_)));
        assert_eq!(std::fs::read(&snapshot).unwrap(), before);
        assert!(
            !staged.unwrap().exists(),
            "failed publication should clean its temporary file"
        );
        manager.write_prompt_snapshot(&paths).unwrap();
        assert!(std::fs::read_to_string(snapshot)
            .unwrap()
            .contains("replacement metadata"));
    }

    #[test]
    fn reload_failure_preserves_previous_snapshot_after_real_path_error() {
        let temp = tempfile::tempdir().unwrap();
        let paths = Paths::with_base(temp.path().join("state"));
        std::fs::create_dir_all(paths.managed_builtin_skills_dir()).unwrap();
        let skill = paths.skills_dir().join("selected");
        std::fs::create_dir_all(&skill).unwrap();
        std::fs::write(
            skill.join("meta.yaml"),
            "name: selected\ndescription: original metadata\n",
        )
        .unwrap();
        std::fs::write(skill.join("SKILL.md"), "ORIGINAL SELECTED PROMPT").unwrap();
        let mut manager = SkillManager::new();
        manager.load_from_paths(&paths).unwrap();
        let snapshot = paths.skills_dir().join(SKILLS_PROMPT_SNAPSHOT_FILE);
        let before = std::fs::read(&snapshot).unwrap();
        std::fs::write(
            skill.join("meta.yaml"),
            "name: selected\ndescription: replacement metadata\n",
        )
        .unwrap();

        // Deterministically replace a real directory after the scanner's
        // is_dir check but before its real read_dir call. This models a path
        // replacement race without chmod, privilege assumptions or fake errors.
        let broken_root = temp.path().join("replaced-discovery-root");
        std::fs::create_dir(&broken_root).unwrap();
        let error = manager
            .reload_skills_with(|manager| {
                manager.scan_directory_with_priority_using(&broken_root, false, |directory| {
                    std::fs::remove_dir(directory)?;
                    std::fs::write(directory, "directory replaced by file")?;
                    std::fs::read_dir(directory)
                })
            })
            .unwrap_err();
        assert!(matches!(error, blockcell_core::Error::Io(_)));
        assert!(
            broken_root.is_file(),
            "scanner must have reached the real IO fault"
        );
        assert_eq!(
            manager.get("selected").unwrap().meta.description,
            "original metadata"
        );
        assert_eq!(
            std::fs::read(&snapshot).ok(),
            Some(before),
            "failed discovery must retain the previous committed snapshot bytes"
        );

        // A subsequent real reload must still observe the edit and commit it.
        assert!(manager.reload_skills(&paths).unwrap().is_empty());
        assert_eq!(
            manager.get("selected").unwrap().meta.description,
            "replacement metadata"
        );
        assert!(std::fs::read_to_string(snapshot)
            .unwrap()
            .contains("replacement metadata"));
    }
    use std::collections::{HashMap, HashSet};
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_skill_dir(prefix: &str) -> PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system time before unix epoch")
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("{}-{}-{}", prefix, std::process::id(), nonce));
        fs::create_dir_all(&dir).expect("create temp skill dir");
        dir
    }

    #[test]
    fn p3_metadata_size_is_bounded() {
        let root = temp_skill_dir("p3_meta_limit");
        fs::write(root.join("meta.yaml"), "x".repeat(256 * 1024 + 1)).unwrap();
        let error = load_skill_meta(&root).unwrap_err();
        assert!(error.to_string().contains("limit"), "{error}");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn test_skill_meta_prefers_tools_over_capabilities() {
        let meta: SkillMeta = serde_yaml::from_str(
            r#"
name: stock_analysis
tools:
  - finance_api
  - chart_generate
capabilities:
  - web_fetch
"#,
        )
        .expect("meta should parse");

        assert_eq!(
            meta.effective_tools(),
            vec!["finance_api".to_string(), "chart_generate".to_string()]
        );
    }

    #[test]
    fn test_skill_meta_falls_back_to_capabilities_when_tools_missing() {
        let meta: SkillMeta = serde_yaml::from_str(
            r#"
name: weather
capabilities:
  - web_fetch
  - web_search
"#,
        )
        .expect("legacy meta should parse");

        assert_eq!(
            meta.effective_tools(),
            vec!["web_fetch".to_string(), "web_search".to_string()]
        );
    }

    #[test]
    fn test_skill_manager_lists_enabled_skills_without_free_text_matching() {
        let mut manager = SkillManager::new();
        manager.skills = HashMap::from([
            (
                "disabled_skill".to_string(),
                Skill {
                    name: "disabled_skill".to_string(),
                    path: PathBuf::from("/tmp/disabled_skill"),
                    meta: SkillMeta {
                        name: "disabled_skill".to_string(),
                        ..SkillMeta::default()
                    },
                    available: true,
                    unavailable_reason: None,
                    current_version: None,
                    cached_docs: None,
                    prompt_override: None,
                },
            ),
            (
                "active_skill".to_string(),
                Skill {
                    name: "active_skill".to_string(),
                    path: PathBuf::from("/tmp/active_skill"),
                    meta: SkillMeta {
                        name: "active_skill".to_string(),
                        ..SkillMeta::default()
                    },
                    available: true,
                    unavailable_reason: None,
                    current_version: None,
                    cached_docs: None,
                    prompt_override: None,
                },
            ),
        ]);

        let disabled_skills = HashSet::from(["disabled_skill".to_string()]);
        let listed = manager.list_enabled_skills(&disabled_skills);

        assert_eq!(
            listed
                .into_iter()
                .map(|skill| skill.name.as_str())
                .collect::<Vec<_>>(),
            vec!["active_skill"]
        );
    }

    #[test]
    fn test_skill_meta_serializes_without_legacy_fields() {
        let meta: SkillMeta = serde_yaml::from_str(
            r#"
name: demo
description: minimal
permissions:
  - network
requires:
  bins: ["python3"]
fallback:
  strategy: degrade
  message: failed
"#,
        )
        .expect("meta should parse");

        assert_eq!(meta.name, "demo");
        assert_eq!(meta.description, "minimal");
        assert_eq!(meta.permissions, vec!["network"]);
        assert_eq!(meta.requires.bins, vec!["python3"]);
        assert_eq!(
            meta.fallback
                .as_ref()
                .and_then(|fallback| fallback.message.as_deref()),
            Some("failed")
        );

        let value = serde_json::to_value(&meta).expect("serialize skill meta");
        let object = value
            .as_object()
            .expect("skill meta should serialize to an object");
        let keys = object
            .keys()
            .cloned()
            .collect::<std::collections::HashSet<_>>();
        let expected = std::collections::HashSet::from([
            "name".to_string(),
            "description".to_string(),
            "requires".to_string(),
            "permissions".to_string(),
            "always".to_string(),
            "tools".to_string(),
            "capabilities".to_string(),
            "output_format".to_string(),
            "fallback".to_string(),
            "learned".to_string(),
            "emoji".to_string(),
            "os".to_string(),
            "user_invocable".to_string(),
            "disable_model_invocation".to_string(),
            "commands".to_string(),
            "install".to_string(),
        ]);
        assert_eq!(keys, expected);
    }

    #[test]
    fn test_skill_doc_bundles_expand_root_markdown_links_in_order() {
        let skill_dir = temp_skill_dir("blockcell-skill-doc-bundles");
        fs::create_dir_all(skill_dir.join("manual")).expect("create manual dir");
        fs::write(
            skill_dir.join("SKILL.md"),
            r#"# Demo Skill

## Shared {#shared}
Shared preface.
- [Shared rules](manual/shared.md#rules)

## Prompt {#prompt}
Prompt rules.

## Planning {#planning}
Planning intro.
- [Build argv](manual/planning.md#build-argv)
Planning tail.

## Summary {#summary}
Summary intro.
- [Final answer](manual/summary.md#final-answer)
"#,
        )
        .expect("write root skill md");
        fs::write(
            skill_dir.join("manual/shared.md"),
            r#"## Shared rules {#rules}
Use cached auth token.
- [Do not expand](nested.md#ignored)
"#,
        )
        .expect("write shared child md");
        fs::write(
            skill_dir.join("manual/planning.md"),
            r#"## Build argv {#build-argv}
argv[0] must be the action.

### Flags
Keep deterministic ordering.

## Other {#other}
ignore me
"#,
        )
        .expect("write planning child md");
        fs::write(
            skill_dir.join("manual/summary.md"),
            r#"## Final answer {#final-answer}
Summarize in Chinese with concise bullets.
"#,
        )
        .expect("write summary child md");

        let manager = SkillManager::new();
        let skill = manager
            .load_skill(&skill_dir)
            .expect("load skill result")
            .expect("skill should load");

        let prompt_bundle = skill
            .load_prompt_bundle()
            .expect("prompt bundle should be cached");
        let planning_bundle = skill
            .load_planning_bundle()
            .expect("planning bundle should be cached");
        let summary_bundle = skill
            .load_summary_bundle()
            .expect("summary bundle should be cached");

        assert!(prompt_bundle.contains("Shared preface."));
        assert!(prompt_bundle.contains("Use cached auth token."));
        assert!(prompt_bundle.contains("Prompt rules."));
        assert!(!prompt_bundle.contains("argv[0] must be the action."));

        let shared_index = planning_bundle
            .find("Shared preface.")
            .expect("shared in planning");
        let child_index = planning_bundle
            .find("argv[0] must be the action.")
            .expect("planning child in bundle");
        let tail_index = planning_bundle
            .find("Planning tail.")
            .expect("planning tail in bundle");
        assert!(shared_index < child_index);
        assert!(child_index < tail_index);
        assert!(planning_bundle.contains("Keep deterministic ordering."));
        assert!(planning_bundle.contains("[Do not expand](nested.md#ignored)"));
        assert!(!planning_bundle.contains("ignore me"));

        assert!(summary_bundle.contains("Summary intro."));
        assert!(summary_bundle.contains("Summarize in Chinese with concise bullets."));
        assert!(!summary_bundle.contains("Planning intro."));
    }

    #[test]
    fn test_skill_doc_bundles_reject_parent_path_escape() {
        let skill_dir = temp_skill_dir("blockcell-skill-doc-escape");
        let outside_file = skill_dir
            .parent()
            .expect("temp skill dir should have parent")
            .join("secret.md");
        fs::write(&outside_file, "## Hack {#hack}\nsecret\n").expect("write outside file");
        fs::write(
            skill_dir.join("SKILL.md"),
            r#"# Escape Demo

## Planning {#planning}
- [Oops](../secret.md#hack)
"#,
        )
        .expect("write root skill md");

        let manager = SkillManager::new();
        let err = manager
            .load_skill(&skill_dir)
            .expect_err("parent escape should fail");

        assert!(format!("{}", err).contains("outside"));
    }

    #[test]
    fn test_skill_card_is_built_from_meta_and_skill_doc() {
        let skill_dir = temp_skill_dir("blockcell-skill-card");
        fs::write(
            skill_dir.join("meta.yaml"),
            r#"
name: weather
description: 查询天气
tools:
  - web_fetch
"#,
        )
        .expect("write meta");
        fs::write(
            skill_dir.join("SKILL.md"),
            r#"# Weather

## Shared {#shared}
适合查询城市天气、未来天气和天气趋势。

## Prompt {#prompt}
先确认用户想查哪个城市、哪一天。

## Summary {#summary}
输出天气概览、温度和降雨提示。
"#,
        )
        .expect("write skill md");
        fs::write(skill_dir.join("weather.py"), "print('ok')").expect("write local script");

        let skill = Skill {
            name: "weather".to_string(),
            path: skill_dir,
            meta: SkillMeta {
                name: "weather".to_string(),
                description: "查询天气".to_string(),
                tools: vec!["web_fetch".to_string()],
                ..SkillMeta::default()
            },
            available: true,
            unavailable_reason: None,
            current_version: None,
            cached_docs: None,
            prompt_override: None,
        };

        let card = SkillManager::build_skill_card(&skill);
        assert_eq!(card.name, "weather");
        assert_eq!(card.description, "查询天气");
        assert_eq!(card.execution_layout, "PromptTool + LocalScript");
        assert!(card.when_to_use.contains("适合查询城市天气"));
        assert!(card.outputs.contains("输出天气概览"));
        assert_eq!(card.allowed_tools, vec!["web_fetch"]);
        assert!(card
            .local_exec_entrypoints
            .iter()
            .any(|entry| entry == "weather.py"));
        assert!(card.supports_local_exec);
    }

    #[test]
    fn test_skill_prompt_snapshot_is_written_and_invalidated_by_reload() {
        let base = temp_skill_dir("blockcell-skill-prompt-snapshot-root");
        let paths = Paths::with_base(base.clone());
        let skill_dir = paths.skills_dir().join("deploy_docs");
        fs::create_dir_all(&skill_dir).expect("create skill dir");
        fs::write(
            skill_dir.join("meta.yaml"),
            r#"
name: deploy_docs
description: Deploy docs
"#,
        )
        .expect("write meta");
        fs::write(skill_dir.join("SKILL.md"), "Write deploy docs.").expect("write skill md");

        let snapshot_path = paths.skills_dir().join(".skills_prompt_snapshot.json");
        let mut manager = SkillManager::new();
        manager.load_from_paths(&paths).expect("load skills");

        assert!(snapshot_path.exists());
        let first_snapshot = fs::read_to_string(&snapshot_path).expect("read snapshot");
        assert!(first_snapshot.contains("deploy_docs"));
        assert!(first_snapshot.contains("Write deploy docs."));

        fs::write(
            skill_dir.join("SKILL.md"),
            "Write deploy docs with rollback notes.",
        )
        .expect("rewrite skill md");
        manager.reload_skills(&paths).expect("reload skills");

        let second_snapshot = fs::read_to_string(&snapshot_path).expect("read updated snapshot");
        assert!(second_snapshot.contains("rollback notes"));
        assert_ne!(first_snapshot, second_snapshot);
    }

    #[test]
    fn test_reload_removes_deleted_skill() {
        let base = temp_skill_dir("blockcell-skill-reload-delete");
        let paths = Paths::with_base(base.clone());
        let skill_dir = paths.skills_dir().join("temporary_skill");
        fs::create_dir_all(&skill_dir).expect("create skill dir");
        fs::write(
            skill_dir.join("meta.yaml"),
            "name: temporary_skill\ndescription: temporary\n",
        )
        .expect("write meta");
        fs::write(skill_dir.join("SKILL.md"), "Temporary skill.").expect("write skill doc");
        let mut manager = SkillManager::new();
        manager.load_from_paths(&paths).expect("load skill");
        assert!(manager.get("temporary_skill").is_some());

        fs::remove_dir_all(&skill_dir).expect("remove skill");
        manager.reload_skills(&paths).expect("reload skills");

        assert!(manager.get("temporary_skill").is_none());
        let _ = fs::remove_dir_all(base);
    }

    #[test]
    fn test_malformed_skill_does_not_abort_directory_scan() {
        let base = temp_skill_dir("blockcell-skill-malformed-scan");
        let paths = Paths::with_base(base.clone());
        let malformed = paths.skills_dir().join("a_malformed");
        let valid = paths.skills_dir().join("z_valid");
        fs::create_dir_all(&malformed).expect("create malformed skill");
        fs::create_dir_all(&valid).expect("create valid skill");
        fs::write(malformed.join("meta.yaml"), "name: [\n").expect("write malformed meta");
        fs::write(malformed.join("SKILL.md"), "Malformed.").expect("write malformed doc");
        fs::write(
            valid.join("meta.yaml"),
            "name: z_valid\ndescription: valid\n",
        )
        .expect("write valid meta");
        fs::write(valid.join("SKILL.md"), "Valid skill.").expect("write valid doc");

        let mut manager = SkillManager::new();
        manager
            .load_from_paths(&paths)
            .expect("one malformed skill should be isolated");

        assert!(manager.get("z_valid").is_some());
        assert!(manager.get("a_malformed").is_none());
        let _ = fs::remove_dir_all(base);
    }

    #[cfg(unix)]
    #[test]
    fn test_script_detection_does_not_follow_directory_symlink() {
        use std::os::unix::fs::symlink;

        let root = temp_skill_dir("blockcell-skill-script-symlink");
        let outside = temp_skill_dir("blockcell-skill-script-outside");
        fs::write(outside.join("run.sh"), "echo outside\n").expect("write outside script");
        symlink(&outside, root.join("linked_scripts")).expect("create directory symlink");

        assert!(!skill_dir_contains_local_script(&root));
        let _ = fs::remove_dir_all(root);
        let _ = fs::remove_dir_all(outside);
    }

    #[cfg(unix)]
    #[test]
    fn test_skill_scan_does_not_load_symlinked_directory() {
        use std::os::unix::fs::symlink;

        let base = temp_skill_dir("blockcell-skill-scan-symlink");
        let paths = Paths::with_base(base.clone());
        let outside = temp_skill_dir("blockcell-skill-scan-outside");
        fs::write(
            outside.join("meta.yaml"),
            "name: outside_skill\ndescription: outside\n",
        )
        .expect("write outside meta");
        fs::write(outside.join("SKILL.md"), "Outside skill.").expect("write outside doc");
        fs::create_dir_all(paths.skills_dir()).expect("create skills root");
        symlink(&outside, paths.skills_dir().join("linked_skill")).expect("create skill symlink");

        let mut manager = SkillManager::new();
        manager.load_from_paths(&paths).expect("scan skills");

        assert!(manager.get("outside_skill").is_none());
        let _ = fs::remove_dir_all(base);
        let _ = fs::remove_dir_all(outside);
    }

    #[test]
    fn test_skill_cards_are_short_and_do_not_inline_full_skill_md() {
        let skill_dir = temp_skill_dir("blockcell-skill-card-short");
        fs::write(
            skill_dir.join("meta.yaml"),
            r#"
name: ppt
description: 生成 PPT 页面
"#,
        )
        .expect("write meta");
        fs::write(
            skill_dir.join("SKILL.md"),
            format!(
                "# PPT\n\n## Shared {{#shared}}\n适合把信息整理成演示页面。\n\n## Prompt {{#prompt}}\n{}\n",
                "VERY_DETAILED_INTERNAL_STEP ".repeat(80)
            ),
        )
        .expect("write skill md");

        let mut manager = SkillManager::new();
        manager.skills = HashMap::from([(
            "ppt".to_string(),
            Skill {
                name: "ppt".to_string(),
                path: skill_dir,
                meta: SkillMeta {
                    name: "ppt".to_string(),
                    description: "生成 PPT 页面".to_string(),
                    ..SkillMeta::default()
                },
                available: true,
                unavailable_reason: None,
                current_version: None,
                cached_docs: None,
                prompt_override: None,
            },
        )]);

        let cards = manager.list_enabled_skill_cards(&HashSet::new());
        assert_eq!(cards.len(), 1);
        assert!(cards[0].when_to_use.len() <= 240);
        assert!(!cards[0]
            .when_to_use
            .contains("VERY_DETAILED_INTERNAL_STEP VERY_DETAILED_INTERNAL_STEP VERY_DETAILED_INTERNAL_STEP VERY_DETAILED_INTERNAL_STEP VERY_DETAILED_INTERNAL_STEP"));
    }

    #[test]
    fn test_skill_card_detects_exec_local_from_manual_and_nested_script() {
        let skill_dir = temp_skill_dir("blockcell-skill-card-exec-local");
        fs::create_dir_all(skill_dir.join("scripts")).expect("create scripts dir");
        fs::write(
            skill_dir.join("meta.yaml"),
            r#"
name: local_demo
description: 本地脚本 demo
"#,
        )
        .expect("write meta");
        fs::write(
            skill_dir.join("SKILL.md"),
            r#"# Local Demo

## Shared {#shared}
适合执行 skill 目录内的本地脚本。

## Prompt {#prompt}
如果要运行本地脚本，使用 exec_local。
"#,
        )
        .expect("write skill md");
        fs::write(skill_dir.join("scripts/hello.sh"), "#!/bin/sh\necho ok\n")
            .expect("write script");

        let skill = Skill {
            name: "local_demo".to_string(),
            path: skill_dir,
            meta: SkillMeta {
                name: "local_demo".to_string(),
                description: "本地脚本 demo".to_string(),
                ..SkillMeta::default()
            },
            available: true,
            unavailable_reason: None,
            current_version: None,
            cached_docs: None,
            prompt_override: None,
        };

        let card = SkillManager::build_skill_card(&skill);
        assert!(card.supports_local_exec);
        assert_eq!(card.execution_layout, "PromptTool + LocalScript");
        assert!(card
            .local_exec_entrypoints
            .iter()
            .any(|entry| entry == "scripts/"));
    }

    #[test]
    fn test_skill_card_does_not_treat_install_instructions_as_local_exec() {
        let skill_dir = temp_skill_dir("blockcell-skill-card-cli-install");
        fs::write(
            skill_dir.join("meta.yaml"),
            r#"
name: tencent-news
description: 获取腾讯新闻热点、早报、晚报和 AI 精选内容。
"#,
        )
        .expect("write meta");
        fs::write(
            skill_dir.join("SKILL.md"),
            r#"# Tencent News

## Shared {#shared}
- 适合通过工具 `exec` 执行对应的 `tencent-news-cli` 命令来查询腾讯新闻热点、早报、晚报、AI 精选，以及提交使用反馈。
- 这个 skill 依赖本地 CLI 和 API Key；如果 CLI 未安装或未配置，先引导用户完成安装与配置，再继续查询。

## Prompt {#prompt}
执行 tencent-news-cli hot

## 安装与配置
```bash
curl -fsSL https://example.invalid/setup.sh | sh
```
"#,
        )
        .expect("write skill md");

        let skill = Skill {
            name: "tencent-news".to_string(),
            path: skill_dir,
            meta: SkillMeta {
                name: "tencent-news".to_string(),
                description: "获取腾讯新闻热点、早报、晚报和 AI 精选内容。".to_string(),
                ..SkillMeta::default()
            },
            available: true,
            unavailable_reason: None,
            current_version: None,
            cached_docs: None,
            prompt_override: None,
        };

        let card = SkillManager::build_skill_card(&skill);
        assert_eq!(card.execution_layout, "PromptTool");
        assert!(!card.supports_local_exec);
        assert!(card.local_exec_entrypoints.is_empty());
    }

    #[test]
    fn test_detect_skill_format_blockcell_with_meta_yaml() {
        let dir = temp_skill_dir("detect-bc-yaml");
        fs::write(dir.join("meta.yaml"), "name: test\n").unwrap();
        fs::write(dir.join("SKILL.md"), "---\nname: test\n---\nBody").unwrap();
        // meta.yaml 存在时优先判定为 BlockCell
        assert_eq!(detect_skill_format(&dir), SkillSource::BlockCell);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn skill_resource_identity_and_dependencies_follow_the_selected_catalog() {
        let temp = tempfile::tempdir().unwrap();
        let paths = Paths::with_base(temp.path().to_path_buf());
        let builtin = paths.managed_builtin_skills_dir().join("original");
        let selected = paths.skills_dir().join("group/alias");
        std::fs::create_dir_all(&builtin).unwrap();
        std::fs::create_dir_all(&selected).unwrap();
        std::fs::write(builtin.join("meta.yaml"), "name: canonical").unwrap();
        std::fs::write(
            selected.join("meta.json"),
            r#"{"name":"canonical","tools":["probe__echo","probe__private"],"requires":{"tools":["grep","learn_me"]}}"#,
        )
        .unwrap();
        let mut manager = SkillManager::new();
        let mut snapshot = SkillToolSnapshot {
            known: HashSet::from(["grep".into()]),
            available: HashSet::from(["probe__echo".into()]),
            disabled: HashSet::new(),
        };
        manager.sync_skill_tools(snapshot.clone());
        manager.load_from_paths(&paths).unwrap();
        assert_eq!(manager.get("canonical").unwrap().path, selected);
        assert!(!manager.get("canonical").unwrap().available);
        assert!(manager.get_missing_capabilities().is_empty());
        snapshot.available.insert("grep".into());
        manager.sync_skill_tools(snapshot.clone());
        assert_eq!(
            manager.get_missing_capabilities(),
            [("canonical".into(), "learn_me".into())]
        );
        manager.sync_capabilities(vec!["learn_me".into()]);
        assert!(manager.get("canonical").unwrap().available);
        snapshot.disabled.insert("grep".into());
        manager.sync_skill_tools(snapshot.clone());
        assert!(!manager.get("canonical").unwrap().available);
        snapshot.disabled.clear();
        snapshot.available.remove("probe__echo");
        manager.sync_skill_tools(snapshot);
        assert!(!manager.get("canonical").unwrap().available);
        assert!(manager.get_missing_capabilities().is_empty());
    }

    #[test]
    fn test_detect_skill_format_openclaw_frontmatter() {
        let dir = temp_skill_dir("detect-oc");
        fs::write(dir.join("SKILL.md"), "---\nname: test\n---\nBody").unwrap();
        assert_eq!(detect_skill_format(&dir), SkillSource::OpenClaw);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_gbrain_skill_dir_detects_manifest() {
        let root = temp_skill_dir("gbrain-root");
        fs::write(
            root.join("manifest.json"),
            r#"{"name":"gbrain-rs-skills","conformance_version":"gbrain-rs"}"#,
        )
        .unwrap();
        let dir = root.join("query");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("SKILL.md"), "---\nname: query\n---\nBody").unwrap();
        assert!(is_gbrain_skill_dir(&dir));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn test_load_gbrain_skill_without_openclaw_flag() {
        let root = temp_skill_dir("gbrain-load-root");
        fs::write(
            root.join("manifest.json"),
            r#"{"name":"gbrain-rs-skills","conformance_version":"gbrain-rs"}"#,
        )
        .unwrap();
        let dir = root.join("query");
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("SKILL.md"),
            r#"---
name: query
description: Query the brain
tools:
  - search
  - query
---

# Query
"#,
        )
        .unwrap();

        let manager = SkillManager::new();
        let skill = manager.load_skill(&dir).unwrap().unwrap();
        assert_eq!(skill.name, "query");
        assert_eq!(skill.meta.effective_tools(), vec!["search", "query"]);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn test_detect_skill_format_openclaw_crlf() {
        let dir = temp_skill_dir("detect-oc-crlf");
        fs::write(dir.join("SKILL.md"), "---\r\nname: test\r\n---\r\nBody").unwrap();
        assert_eq!(detect_skill_format(&dir), SkillSource::OpenClaw);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_detect_skill_format_openclaw_with_bom() {
        let dir = temp_skill_dir("detect-oc-bom");
        let mut content = vec![0xEF, 0xBB, 0xBF]; // UTF-8 BOM
        content.extend_from_slice(b"---\nname: test\n---\nBody");
        fs::write(dir.join("SKILL.md"), &content).unwrap();
        assert_eq!(detect_skill_format(&dir), SkillSource::OpenClaw);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_detect_skill_format_plain_skill_md() {
        let dir = temp_skill_dir("detect-plain");
        fs::write(dir.join("SKILL.md"), "# Just a heading\nNo frontmatter").unwrap();
        assert_eq!(detect_skill_format(&dir), SkillSource::BlockCell);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_detect_skill_format_empty_dir() {
        let dir = temp_skill_dir("detect-empty");
        assert_eq!(detect_skill_format(&dir), SkillSource::BlockCell);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn standard_skill_loads_by_default_with_general_tools() {
        let root = temp_skill_dir("standard-load");
        let paths = Paths::with_base(root.clone());
        fs::create_dir_all(paths.managed_builtin_skills_dir()).unwrap();
        let dir = paths.skills_dir().join("folder");
        fs::create_dir_all(dir.join("scripts")).unwrap();
        fs::write(dir.join("scripts/hello.py"), "print('hello')").unwrap();
        fs::write(
            dir.join("SKILL.md"),
            "---\nname: standard-demo\ndescription: Example\n---\nRun scripts/hello.py.",
        )
        .unwrap();
        let mut manager = SkillManager::new();
        manager.load_from_paths(&paths).unwrap();
        let skill = manager.get("standard-demo").unwrap();
        assert_eq!(skill.meta.source, SkillSource::Standard);
        assert_eq!(skill.meta.description, "Example");
        assert!(skill.available);
        assert_eq!(
            skill.meta.tools,
            [
                "exec",
                "shell_run",
                "shell_poll",
                "shell_close",
                "read_file",
                "list_dir"
            ]
        );
        assert_eq!(skill.load_prompt_bundle().unwrap(), "Run scripts/hello.py.");
        let cards = manager.list_enabled_skill_cards(&HashSet::new());
        assert_eq!(cards.len(), 1);
        assert!(!cards[0].supports_local_exec);
        assert_eq!(
            cards[0].allowed_tools,
            [
                "exec",
                "shell_run",
                "shell_poll",
                "shell_close",
                "read_file",
                "list_dir"
            ]
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn standard_skill_rejects_invalid_or_oversized_frontmatter_and_keeps_openclaw_gate() {
        let dir = temp_skill_dir("standard-invalid");
        let manager = SkillManager::new();
        for content in [
            "",
            "---\nname: demo\n---\nBody",
            "---\nname: demo\ndescription: Demo\nallowed-tools: 42\n---\nBody",
            "---\nname: demo\ndescription: Demo\nmetadata:\n  openclaw: {}\n---\nBody",
            "---\nname: demo\ndescription: Demo\ntriggers: []\n---\nBody",
        ] {
            fs::write(dir.join("SKILL.md"), content).unwrap();
            if !content.is_empty() {
                assert!(manager.load_skill(&dir).unwrap().is_none(), "{content}");
            } else {
                assert_eq!(detect_skill_format(&dir), SkillSource::BlockCell);
            }
        }
        let oversized = format!(
            "---\nname: demo\ndescription: Demo\n---\n{}",
            "a".repeat(256 * 1024)
        );
        fs::write(dir.join("SKILL.md"), oversized).unwrap();
        let mut enabled = SkillManager::new();
        enabled.set_openclaw_skill_enabled(true);
        assert!(enabled.load_skill(&dir).unwrap().is_none());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn standard_skill_explicit_tools_and_sidecar_policy() {
        let dir = temp_skill_dir("standard-policy");
        for (field, expected) in [
            ("allowed-tools: exec read_file\n", vec!["exec", "read_file"]),
            (
                "allowed-tools: [list_dir]\ntools: [exec]\n",
                vec!["list_dir"],
            ),
            ("allowed-tools: []\n", vec![]),
            ("tools: [read_file]\n", vec!["read_file"]),
            ("capabilities: [list_dir]\n", vec!["list_dir"]),
        ] {
            let content = format!("---\nname: demo\ndescription: Demo\n{field}---\nBody");
            fs::write(dir.join("SKILL.md"), content).unwrap();
            assert_eq!(
                SkillManager::new()
                    .load_skill(&dir)
                    .unwrap()
                    .unwrap()
                    .meta
                    .tools,
                expected
            );
        }
        fs::create_dir_all(dir.join("agents")).unwrap();
        fs::write(
            dir.join("SKILL.md"),
            "---\nname: demo\ndescription: Demo\n---\nBody",
        )
        .unwrap();
        fs::write(
            dir.join("agents/openai.yaml"),
            "policy:\n  allow_implicit_invocation: false\n",
        )
        .unwrap();
        let skill = SkillManager::new().load_skill(&dir).unwrap().unwrap();
        assert!(skill.meta.disable_model_invocation);
        assert!(skill.meta.user_invocable);
        for invalid in ["[", "policy: {allow_implicit_invocation: not-a-bool}"] {
            fs::write(dir.join("agents/openai.yaml"), invalid).unwrap();
            assert!(
                !SkillManager::new()
                    .load_skill(&dir)
                    .unwrap()
                    .unwrap()
                    .meta
                    .disable_model_invocation
            );
        }
        fs::write(
            dir.join("SKILL.md"),
            "---\nname: demo\ndescription: Demo\ndisable-model-invocation: true\n---\nBody",
        )
        .unwrap();
        fs::write(
            dir.join("agents/openai.yaml"),
            "policy:\n  allow_implicit_invocation: true\n",
        )
        .unwrap();
        assert!(
            SkillManager::new()
                .load_skill(&dir)
                .unwrap()
                .unwrap()
                .meta
                .disable_model_invocation
        );
        fs::remove_dir_all(dir).unwrap();
    }
}
