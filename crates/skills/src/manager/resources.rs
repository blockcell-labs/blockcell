use super::{
    detect_skill_format, is_internal_skill_directory_name, read_meta_bounded, SkillMeta,
    SkillSource,
};
use blockcell_core::{Error, Result};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

const MARKERS: &[&str] = &[
    "meta.yaml",
    "meta.json",
    "SKILL.md",
    "SKILL.rhai",
    "SKILL.py",
];
const MAX_META_BYTES: u64 = 256 * 1024;

#[derive(Debug)]
pub struct SkillResource {
    pub id: String,
    pub name: String,
    pub path: PathBuf,
    pub meta: SkillMeta,
    pub(super) prompt: Option<String>,
}

impl SkillResource {
    pub fn category(&self) -> &str {
        self.id
            .rsplit_once('/')
            .map_or("", |(category, _)| category)
    }

    pub(crate) fn read(root: &Path, path: &Path) -> Result<Self> {
        let id = path
            .strip_prefix(root)
            .ok()
            .and_then(Path::to_str)
            .ok_or_else(|| Error::Skill(format!("Invalid skill path: {}", path.display())))?
            .replace('\\', "/");
        let (mut meta, prompt) = parse_metadata(path)?;
        let name = match meta.name.trim() {
            "" => id.clone(),
            name if name.starts_with('.')
                || name.contains(['/', '\\', ':'])
                || name.chars().any(char::is_control) =>
            {
                return Err(Error::Skill(format!("Invalid skill name: {name}")));
            }
            name => name.to_owned(),
        };
        meta.name.clone_from(&name);
        Ok(Self {
            id,
            name,
            path: path.to_owned(),
            meta,
            prompt,
        })
    }
}

fn parse_metadata(path: &Path) -> Result<(SkillMeta, Option<String>)> {
    if path.is_symlink()
        || MARKERS
            .iter()
            .chain(["agents", "agents/openai.yaml"].iter())
            .any(|name| path.join(name).is_symlink())
    {
        return Err(Error::Skill(format!(
            "Symlink in skill assets: {}",
            path.display()
        )));
    }
    let yaml = path.join("meta.yaml");
    let json = path.join("meta.json");
    if yaml.try_exists()? {
        let mut meta: SkillMeta = serde_yaml::from_str(&read_meta_bounded(&yaml, MAX_META_BYTES)?)?;
        if json.is_file() && (meta.version.is_none() || meta.updated_at.is_none()) {
            if let Some(supplement) = read_meta_bounded(&json, MAX_META_BYTES)
                .ok()
                .and_then(|raw| serde_json::from_str::<SkillMeta>(&raw).ok())
            {
                meta.version = meta.version.or(supplement.version);
                meta.updated_at = meta.updated_at.or(supplement.updated_at);
            }
        }
        return Ok((meta, None));
    }
    if json.try_exists()? {
        return Ok((
            serde_json::from_str(&read_meta_bounded(&json, MAX_META_BYTES)?)?,
            None,
        ));
    }
    let source = detect_skill_format(path);
    if source == SkillSource::BlockCell {
        let mut meta = SkillMeta::default();
        let markdown = path.join("SKILL.md");
        if markdown.is_file() {
            use std::io::Read;
            let mut preview = Vec::new();
            std::fs::File::open(markdown)?
                .take(8192)
                .read_to_end(&mut preview)?;
            let text = String::from_utf8_lossy(&preview);
            if let Some(line) = text.lines().map(str::trim).find(|line| !line.is_empty()) {
                meta.description = line
                    .trim_start_matches('#')
                    .trim()
                    .chars()
                    .take(160)
                    .collect();
            }
        }
        return Ok((meta, None));
    }
    let content = read_meta_bounded(&path.join("SKILL.md"), MAX_META_BYTES)?;
    let (meta, body) = if source == SkillSource::Standard {
        crate::openclaw_parser::parse_standard_skill(path, &content)?
    } else {
        crate::openclaw_parser::parse_openclaw_skill(path, &content)?
    };
    Ok((meta, Some(body)))
}

pub fn load_skill_meta(path: &Path) -> Result<SkillMeta> {
    parse_metadata(path).map(|(meta, _)| meta)
}

pub fn discover_skills(roots: &[PathBuf]) -> Result<Vec<SkillResource>> {
    let mut selected = BTreeMap::new();
    for root in roots {
        if root.try_exists()? && root.is_dir() && !root.is_symlink() {
            selected.extend(scan_root(root, std::fs::read_dir(root)?)?);
        }
    }
    Ok(selected.into_values().collect())
}

pub(super) fn scan_root(
    root: &Path,
    entries: std::fs::ReadDir,
) -> Result<BTreeMap<String, SkillResource>> {
    let mut selected = BTreeMap::new();
    let mut stack = vec![entries];
    while let Some(entries) = stack.pop() {
        let mut entries = entries.collect::<std::io::Result<Vec<_>>>()?;
        entries.sort_by_key(|entry| entry.file_name());
        for entry in entries {
            if !entry.file_type()?.is_dir()
                || is_internal_skill_directory_name(&entry.file_name().to_string_lossy())
            {
                continue;
            }
            let path = entry.path();
            let marked = MARKERS.iter().any(|name| path.join(name).is_file());
            if !marked || path.join("manifest.json").is_file() {
                stack.push(std::fs::read_dir(&path)?);
            }
            if !marked {
                continue;
            }
            match SkillResource::read(root, &path) {
                Ok(resource) => {
                    if let Some(previous) = selected.insert(resource.name.clone(), resource) {
                        return Err(Error::Skill(format!(
                            "Duplicate skill '{}' in {} and {}",
                            previous.name,
                            previous.path.display(),
                            path.display()
                        )));
                    }
                }
                Err(error) => {
                    tracing::warn!(path = %path.display(), %error, "Skipping invalid skill")
                }
            }
        }
    }
    Ok(selected)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discovery_separates_management_id_from_callable_name() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().to_path_buf();
        let path = root.join("category/pack/alias");
        std::fs::create_dir_all(&path).unwrap();
        std::fs::write(root.join("category/pack/manifest.json"), "{}").unwrap();
        std::fs::write(
            path.join("SKILL.md"),
            "---\nname: canonical\ndescription: Test\nallowed-tools: grep\n---\nhello",
        )
        .unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&root, root.join("cycle")).unwrap();
        let found = discover_skills(std::slice::from_ref(&root)).unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].name, "canonical");
        assert_eq!(found[0].id, "category/pack/alias");
        assert_eq!(load_skill_meta(&path).unwrap().tools, ["grep"]);
        std::fs::create_dir(root.join("conflict")).unwrap();
        std::fs::write(root.join("conflict/meta.yaml"), "name: canonical").unwrap();
        assert!(discover_skills(&[root]).is_err());
    }
}
