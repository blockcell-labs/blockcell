use regex::Regex;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path, PathBuf};
use std::sync::LazyLock;

const MAX_FILE: usize = 384 * 1024;
const MAX_BYTES: usize = 2 * 1024 * 1024;

#[derive(Default)]
pub(super) struct Review {
    sources: BTreeMap<PathBuf, Vec<Region>>,
}

struct Region {
    start: usize,
    text: String,
    full: bool,
}

fn relative(root: &Path, path: &str) -> Option<PathBuf> {
    let absolute = root.join(path);
    let relative = absolute.strip_prefix(root).ok()?;
    relative
        .components()
        .all(|part| matches!(part, Component::Normal(_)))
        .then(|| relative.to_owned())
}

impl Review {
    pub(super) fn invalidate(&mut self, root: &Path, path: &str) {
        if let Some(path) = relative(root, path) {
            self.sources.remove(&path);
        }
    }

    pub(super) fn read(&mut self, path: &Path, file: &Value) {
        let Some(text) = file["content"].as_str() else {
            return;
        };
        let start = file["start_line"].as_u64().unwrap_or(1) as usize;
        let full =
            start <= 1 && file["truncated"] != true && file["end_line"] == file["total_lines"];
        self.store(path, start.max(1), text, full);
    }

    fn store(&mut self, path: &Path, start: usize, text: &str, full: bool) {
        if !matches!(
            path.extension().and_then(|ext| ext.to_str()),
            Some("go" | "y" | "rs" | "py" | "ts")
        ) || path.as_os_str().len() > 256
            || path
                .components()
                .any(|part| !matches!(part, Component::Normal(_)))
        {
            return;
        }
        if full {
            self.sources.remove(path);
        } else if let Some(previous) = self.sources.get_mut(path) {
            let end = start.saturating_add(text.lines().count());
            if start > 0
                && previous.iter().any(|region| {
                    region.start > 0
                        && region.start <= start
                        && region
                            .text
                            .lines()
                            .skip(start - region.start)
                            .take(end - start)
                            .eq(text.lines())
                })
            {
                return;
            }
            previous.retain(|region| {
                region.start != 0
                    && (region.start >= end
                        || region.start.saturating_add(region.text.lines().count()) <= start)
            });
        }
        if text.is_empty()
            || text.len() > MAX_FILE
            || (self.sources.len() >= 64 && !self.sources.contains_key(path))
        {
            return;
        }
        let bytes: usize = self
            .sources
            .values()
            .flatten()
            .map(|region| region.text.len())
            .sum();
        if bytes + text.len() > MAX_BYTES {
            return;
        }
        let regions = self.sources.entry(path.to_owned()).or_default();
        if regions.len() < 24 {
            regions.push(Region {
                start,
                text: text.into(),
                full,
            });
        }
    }

    pub(super) fn wrote(&mut self, root: &Path, args: &Value) {
        let files = args["files"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_else(|| std::slice::from_ref(args));
        for file in files {
            let Some(path) = file["path"].as_str().and_then(|path| relative(root, path)) else {
                continue;
            };
            let previous = self.sources.remove(&path);
            if let Some(destination) = file["move_to"].as_str() {
                self.invalidate(root, destination);
            } else if let Some(text) = file["content"].as_str() {
                self.store(&path, 1, text, true);
            } else if file["delete"] != true {
                let edits = file["edits"]
                    .as_array()
                    .map(Vec::as_slice)
                    .unwrap_or_else(|| std::slice::from_ref(file));
                let mut source = previous.and_then(|mut regions| regions.pop());
                let mut replacements = String::new();
                for (index, edit) in edits.iter().enumerate() {
                    let old = edit["old_text"]
                        .as_str()
                        .or_else(|| edit["old_string"].as_str())
                        .unwrap_or_default();
                    let new = edit["new_text"]
                        .as_str()
                        .or_else(|| edit["new_string"].as_str())
                        .unwrap_or_default();
                    if replacements.len() + new.len() >= MAX_FILE || index >= 64 {
                        source = None;
                        replacements.clear();
                        break;
                    }
                    replacements.push_str(new);
                    replacements.push('\n');
                    source = source.and_then(|mut region| {
                        if old.is_empty()
                            || edit["replace_all"] == true
                            || region.text.matches(old).take(2).count() != 1
                            || region.text.len() - old.len() + new.len() > MAX_FILE
                        {
                            return None;
                        }
                        region.text = region.text.replacen(old, new, 1);
                        Some(region)
                    });
                }
                if let Some(region) = source {
                    self.store(&path, region.start, &region.text, region.full);
                } else {
                    self.store(&path, 0, &replacements, false);
                }
            }
        }
    }

    pub(super) fn hint(&self, root: &Path, written: &BTreeSet<String>) -> String {
        let changed: BTreeSet<_> = written
            .iter()
            .filter_map(|path| relative(root, path))
            .collect();
        let mut facts = Facts::default();
        let mut signatures = Signatures::default();
        for (path, regions) in &self.sources {
            let language = path
                .extension()
                .and_then(|ext| ext.to_str())
                .unwrap_or_default();
            let module = if matches!(language, "go" | "y") {
                regions
                    .iter()
                    .find_map(|region| {
                        PACKAGE
                            .captures(&region.text)?
                            .get(1)
                            .map(|name| name.as_str())
                    })
                    .or_else(|| path.parent()?.file_name()?.to_str())
            } else {
                path.file_stem().and_then(|stem| stem.to_str())
            }
            .unwrap_or_default();
            for region in regions {
                let mut block = false;
                let mut function = None;
                for (offset, line) in region.text.lines().enumerate() {
                    let line = line.trim_start();
                    if language == "py" && changed.contains(path) && line.len() <= 2048 {
                        let number = if region.start == 0 {
                            0
                        } else {
                            region.start + offset
                        };
                        let site = Site {
                            path,
                            number,
                            changed: true,
                        };
                        signatures.observe(site, line, &mut function);
                    }
                    if block || line.starts_with("/*") {
                        block = !line.contains("*/");
                        continue;
                    }
                    if line.len() > 2048
                        || line.starts_with(['#', '"', '\'', '`'])
                        || line.starts_with("//")
                    {
                        continue;
                    }
                    let line = line
                        .split("//")
                        .next()
                        .unwrap_or_default()
                        .split('#')
                        .next()
                        .unwrap_or_default();
                    let number = if region.start == 0 {
                        0
                    } else {
                        region.start.saturating_add(offset)
                    };
                    let site = Site {
                        path,
                        number,
                        changed: changed.contains(path),
                    };
                    facts.observe(site, language, module, line);
                }
            }
        }
        let mut findings = facts.findings();
        findings.extend(signatures.differences().take(2));
        if findings.is_empty() {
            return String::new();
        }
        format!("Possible interface mismatches (lexical evidence only, not compiler results; confirm in source): {}. ", json!(findings))
    }
}

static PY_METHOD: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(?:async\s+)?def\s+([a-zA-Z]\w*)\s*\(").unwrap());

#[derive(Default)]
struct Signatures<'source> {
    parameters: BTreeMap<(&'source str, &'source str), Vec<(Site<'source>, String)>>,
}

impl<'source> Signatures<'source> {
    fn observe(
        &mut self,
        site: Site<'source>,
        line: &'source str,
        function: &mut Option<&'source str>,
    ) {
        let mut params = line;
        if let Some(header) = PY_METHOD.captures(line) {
            *function = header.get(1).map(|name| name.as_str());
            params = &line[header.get(0).unwrap().end()..];
        }
        let Some(method) = function.or((site.number == 0).then_some("<edit fragment>")) else {
            return;
        };
        if params.starts_with(')') {
            *function = None;
            return;
        }
        let mut depth = 0usize;
        let mut quote = None;
        let mut escaped = false;
        let mut start = 0;
        let mut value = String::new();
        for (index, ch) in params.char_indices() {
            if let Some(delimiter) = quote {
                if !escaped && ch == delimiter {
                    quote = None;
                }
                escaped = !escaped && ch == '\\';
            } else {
                match ch {
                    '#' => break,
                    '\'' | '"' => quote = Some(ch),
                    '(' | '[' | '{' => depth += 1,
                    ',' | ')' if depth == 0 => {
                        if let Some((name, _)) = params[start..index].split_once(':') {
                            let name = name.trim();
                            if !name.is_empty()
                                && name
                                    .chars()
                                    .all(|symbol| symbol == '_' || symbol.is_alphanumeric())
                                && (site.number != 0 || value.contains('['))
                                && self.parameters.len() < 2048
                            {
                                let sites = self.parameters.entry((method, name)).or_default();
                                if sites.len() < 8
                                    && !sites
                                        .iter()
                                        .any(|(old, text)| old.path == site.path && *text == value)
                                {
                                    sites.push((site, std::mem::take(&mut value)));
                                }
                            }
                        }
                        if ch == ')' {
                            *function = None;
                            return;
                        }
                        start = index + 1;
                        value.clear();
                        continue;
                    }
                    ')' | ']' | '}' => depth = depth.saturating_sub(1),
                    space if space.is_whitespace() => continue,
                    _ => {}
                }
            }
            value.push(ch);
        }
    }

    fn differences(&self) -> impl Iterator<Item = Value> + '_ {
        self.parameters.iter().filter_map(|((method, name), sites)| {
            let [(left, first), (right, second)] = sites.as_slice() else { return None };
            (left.path != right.path && first != second).then(|| json!({
                "function":method, "parameter":name, "sites":[left.location(),right.location()],
                "check":"Compare the type, default and annotation metadata if these are sibling APIs."
            }))
        })
    }
}

static PACKAGE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?m)^\s*package\s+(\w+)").unwrap());
static INTERFACE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^type\s+(\w+)\s+interface\s*\{").unwrap());
static FIELD: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(?:var\s+)?(\w+)\s+(\w+\.\w+)\b").unwrap());
static MEMBER_WRITE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?:^|[;{]\s*)((?:\w+\.)?(\w+)\.\w+)\s*=(?:[^=]|$)").unwrap());
static CONCRETE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\s*&?(\w+\.\w+)\s*\{").unwrap());
static FUNCTION: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(?:(?:pub|export|async)\s+)*(?:def|fn|func|function)\s+(\w+)\s*\(([\w\s,:]*)\)")
        .unwrap()
});
static CALL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\b(\w+)(?:::|\.)(\w+)\s*\(([\w\s,.]*)\)").unwrap());

#[derive(Clone, Copy)]
struct Site<'source> {
    path: &'source Path,
    number: usize,
    changed: bool,
}

impl Site<'_> {
    fn location(self) -> String {
        if self.number == 0 {
            self.path.display().to_string()
        } else {
            format!("{}:{}", self.path.display(), self.number)
        }
    }
}

struct MemberWrite<'source> {
    access: &'source str,
    field: &'source str,
    site: Site<'source>,
    initializer: Option<&'source str>,
}

#[derive(Default)]
struct Facts<'source> {
    interfaces: BTreeMap<String, Vec<Site<'source>>>,
    fields: BTreeMap<(&'source Path, &'source str), Vec<(&'source str, Site<'source>)>>,
    assignments: Vec<MemberWrite<'source>>,
    functions: BTreeMap<(&'source str, &'source str, &'source str), Vec<(usize, Site<'source>)>>,
    calls: Vec<(
        &'source str,
        &'source str,
        &'source str,
        usize,
        Site<'source>,
    )>,
}

fn count_args(args: &str) -> usize {
    args.split(',').filter(|arg| !arg.trim().is_empty()).count()
}

impl<'source> Facts<'source> {
    fn observe(
        &mut self,
        site: Site<'source>,
        language: &'source str,
        module: &'source str,
        line: &'source str,
    ) {
        if matches!(language, "go" | "y") {
            if let Some(decl) = INTERFACE.captures(line) {
                self.interfaces
                    .entry(format!("{module}.{}", &decl[1]))
                    .or_default()
                    .push(site);
            }
            if let Some((_, [field, kind])) = FIELD.captures(line).map(|result| result.extract()) {
                if !matches!(
                    field,
                    "return" | "case" | "type" | "go" | "defer" | "if" | "for"
                ) {
                    self.fields
                        .entry((site.path.parent().unwrap_or(Path::new("")), field))
                        .or_default()
                        .push((kind, site));
                }
            }
            if let Some((_, [access, field])) =
                MEMBER_WRITE.captures(line).map(|result| result.extract())
            {
                let initializer = line.split_once('=').and_then(|(_, value)| {
                    CONCRETE.captures(value)?.get(1).map(|name| name.as_str())
                });
                self.assignments.push(MemberWrite {
                    access,
                    field,
                    site,
                    initializer,
                });
            }
        }
        if let Some((_, [name, params])) = FUNCTION.captures(line).map(|result| result.extract()) {
            if !params
                .split(',')
                .any(|arg| matches!(arg.trim(), "self" | "cls"))
            {
                self.functions
                    .entry((language, module, name))
                    .or_default()
                    .push((count_args(params), site));
            }
        }
        if !line.contains(['\'', '"', '`']) {
            for call in CALL.captures_iter(line) {
                let (_, [namespace, name, args]) = call.extract();
                if !args.contains("...") {
                    self.calls
                        .push((language, namespace, name, count_args(args), site));
                }
            }
        }
    }

    fn findings(&self) -> Vec<Value> {
        let mut findings = Vec::new();
        let mut unresolved = BTreeMap::new();
        for (index, assignment) in self.assignments.iter().enumerate() {
            let MemberWrite {
                access,
                field,
                site: usage,
                ..
            } = *assignment;
            let Some(bindings) = self
                .fields
                .get(&(usage.path.parent().unwrap_or(Path::new("")), field))
            else {
                if usage.changed && unresolved.len() < 2 {
                    let Some((slot, _)) = access.rsplit_once('.') else {
                        continue;
                    };
                    let prior = self.assignments[..index]
                        .iter()
                        .rev()
                        .take(6)
                        .find(|prior| {
                            prior.site.path == usage.path
                                && prior.access == slot
                                && usage.number.saturating_sub(prior.site.number) <= 12
                        });
                    if let Some(concrete) = prior.and_then(|prior| prior.initializer) {
                        let Some((package, _)) = concrete.split_once('.') else {
                            continue;
                        };
                        if self.interfaces.keys().any(|name| {
                            name.split_once('.')
                                .is_some_and(|(prefix, _)| prefix == package)
                        }) {
                            unresolved.entry(slot).or_insert_with(|| json!({
                                "unresolved":slot, "assigned":concrete, "field_write":access,"at":usage.location(),
                                "check":"Find the slot's declared type. Assigning a concrete value does not expose its fields through an interface."
                            }));
                        }
                    }
                }
                continue;
            };
            let Some(&(kind, binding)) = bindings.first() else {
                continue;
            };
            if bindings.iter().any(|(other, _)| *other != kind) {
                continue;
            }
            let Some(declarations) = self.interfaces.get(kind) else {
                continue;
            };
            let &[declaration] = declarations.as_slice() else {
                continue;
            };
            if !(usage.changed
                || declaration.changed
                || bindings.iter().any(|(_, site)| site.changed))
            {
                continue;
            }
            findings.push(json!({"interface":kind,"declared":declaration.location(),"binding":binding.location(),
                "field_write":access,"at":usage.location(),"check":"Interface values do not expose writable fields."}));
            if findings.len() == 4 {
                return findings;
            }
        }
        for &(language, module, name, actual, usage) in &self.calls {
            let Some(declarations) = self.functions.get(&(language, module, name)) else {
                continue;
            };
            let &[(expected, declaration)] = declarations.as_slice() else {
                continue;
            };
            if expected != actual
                && declaration.path != usage.path
                && (usage.changed || declaration.changed)
            {
                findings.push(
                    json!({"function":name,"declared":declaration.location(),"parameters":expected,
                    "called":usage.location(),"arguments":actual}),
                );
                if findings.len() == 4 {
                    break;
                }
            }
        }
        findings.extend(unresolved.into_values().take(4 - findings.len()));
        findings
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handoff_recovery_checks_parallel_signatures_without_normalizing_literals() {
        let root = Path::new("/repo");
        let mut review = Review::default();
        let files = BTreeSet::from(["api.py".into(), "router.py".into()]);
        review.read(Path::new("api.py"), &json!({"content":"def register(\n    self,\n    mode: Annotated[bool, Label(\"strict mode\")] = False,\n):"}));
        review.read(Path::new("router.py"), &json!({"content":"def register(self, mode: Annotated[bool, Label(\"strictmode\")] = False):"}));
        let hint = review.hint(root, &files);
        assert!(
            hint.contains("register")
                && hint.contains("mode")
                && hint.contains("router.py")
                && hint.contains("api.py"),
            "{hint}"
        );
        assert!(review
            .hint(root, &BTreeSet::from(["router.py".into()]))
            .is_empty());
        review.read(Path::new("router.py"), &json!({"content":"def register(self, mode: Annotated[bool,Label(\"strict mode\")] = False):"}));
        assert!(review.hint(root, &files).is_empty());
    }

    #[test]
    fn concrete_assignment_does_not_prove_the_static_type_of_an_unseen_slot() {
        let root = Path::new("/repo");
        let mut review = Review::default();
        let written = BTreeSet::from(["logic/create.go".into()]);
        review.read(
            Path::new("objects/item.go"),
            &json!({"content":"package objects\ntype Item interface { Read() int }"}),
        );
        review.wrote(root, &json!({"path":"logic/create.go","content":"out.data = &objects.Record{}\nif enabled {\n out.data.Name = name\n}"}));
        let hint = review.hint(root, &written);
        assert!(
            hint.contains("out.data.Name")
                && hint.contains("objects.Record")
                && hint.contains("unresolved"),
            "{hint}"
        );
        assert!(!hint.contains("objects.Item"));
        review.read(
            Path::new("logic/fields.go"),
            &json!({"content":"type Result struct {\n data objects.Record\n}"}),
        );
        assert!(review.hint(root, &written).is_empty());
    }

    #[test]
    fn skips_default_arguments_unrelated_namespaces_and_ambiguous_declarations() {
        let root = Path::new("/repo");
        let written = BTreeSet::from(["main.py".into()]);
        let mut review = Review::default();
        review.read(
            Path::new("api.py"),
            &json!({"content":"def parse(text, flag=False):"}),
        );
        review.read(
            Path::new("main.py"),
            &json!({"content":"api.parse(text)\nother.parse(text)"}),
        );
        assert!(review.hint(root, &written).is_empty());
        review.read(
            Path::new("api.py"),
            &json!({"content":"def parse(text, flag):"}),
        );
        let hint = review.hint(root, &written);
        assert!(hint.contains("main.py:1") && !hint.contains("main.py:2"));
        review.read(
            Path::new("legacy/api.py"),
            &json!({"content":"def parse(text):"}),
        );
        assert!(review.hint(root, &written).is_empty());
    }

    #[test]
    fn checks_changed_qualified_calls_and_forgets_stale_signatures() {
        let root = Path::new("/repo");
        let mut review = Review::default();
        let written = BTreeSet::from(["main.rs".into()]);
        review.read(
            Path::new("api.rs"),
            &json!({"content":"pub fn parse(input: Text, flag: bool) {}"}),
        );
        review.wrote(
            root,
            &json!({"path":"main.rs","content":"let value = api::parse(input);"}),
        );
        assert!(review
            .hint(root, &BTreeSet::from(["unrelated.rs".into()]))
            .is_empty());
        let hint = review.hint(root, &written);
        assert!(
            hint.contains("api.rs:1") && hint.contains("main.rs:1"),
            "{hint}"
        );
        review.wrote(root, &json!({"files":[{"path":"/repo/main.rs","edits":[{"old_text":"parse(input)","new_text":"parse(input, true)"}]}]}));
        assert!(review.hint(root, &written).is_empty());
        review.wrote(
            root,
            &json!({"path":"main.rs","old_string":"input, true","new_string":"input"}),
        );
        assert!(!review.hint(root, &written).is_empty());
        review.invalidate(root, "api.rs");
        assert!(review.hint(root, &written).is_empty());
    }

    #[test]
    fn partial_reads_reject_ambiguous_bindings_and_non_writes() {
        let root = Path::new("/repo");
        let written = BTreeSet::from(["engine/use.go".into()]);
        let mut review = Review::default();
        review.read(
            Path::new("model/types.go"),
            &json!({"content":"type Item interface { Read() int }", "start_line":12}),
        );
        review.read(
            Path::new("engine/data.go"),
            &json!({"content":"type State struct {\n item model.Item\n}"}),
        );
        review.read(
            Path::new("engine/data.go"),
            &json!({"content":"}","start_line":3,"end_line":3,"total_lines":3}),
        );
        review.read(
            Path::new("engine/use.go"),
            &json!({"content":"// obj.item.Kind = 1\nobj.item.Read()\nobj.item.Kind == 1"}),
        );
        assert!(review.hint(root, &written).is_empty());
        review.wrote(root, &json!({"path":"engine/use.go","edits":[{"old_text":"missing context","new_text":"obj.item.Kind = 2"}]}));
        assert!(review.hint(root, &written).contains("model/types.go:12"));
        review.read(
            Path::new("engine/source.y"),
            &json!({"content":"item model.Item"}),
        );
        assert!(review.hint(root, &written).contains("model/types.go:12"));
        review.read(
            Path::new("engine/other.go"),
            &json!({"content":"type Other struct {\n item model.Record\n}"}),
        );
        assert!(review.hint(root, &written).is_empty());
        review.invalidate(root, "engine/other.go");
        review.wrote(
            root,
            &json!({"files":[{"path":"model/types.go","delete":true}]}),
        );
        assert!(review.hint(root, &written).is_empty());
    }
}
