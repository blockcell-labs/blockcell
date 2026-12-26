use crate::outline::{declaration, javascript};
use regex::Regex;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, VecDeque};
use std::path::Path;
use std::sync::{Arc, LazyLock, Mutex};

struct Symbol {
    line: usize,
    kind: Box<str>,
    name: Box<str>,
}

type Key = ([u8; 32], bool);

#[derive(Default)]
struct Index {
    entries: HashMap<Key, Arc<[Symbol]>>,
    order: VecDeque<(Key, usize)>,
    bytes: usize,
}

fn declarations(text: &str, js: bool) -> impl Iterator<Item = Symbol> + '_ {
    text.lines().enumerate().filter_map(move |(index, line)| {
        let (kind, name) = declaration(line, js)?;
        Some(Symbol {
            line: index + 1,
            kind: kind.into(),
            name: name.into(),
        })
    })
}

fn symbols(text: &str, js: bool) -> Arc<[Symbol]> {
    static INDEX: LazyLock<Mutex<Index>> = LazyLock::new(Default::default);
    const LIMIT: usize = 16 * 1024 * 1024;
    let key = (Sha256::digest(text.as_bytes()).into(), js);
    if let Some(hit) = INDEX
        .lock()
        .unwrap_or_else(|err| err.into_inner())
        .entries
        .get(&key)
    {
        return hit.clone();
    }
    let entries: Arc<[Symbol]> = declarations(text, js).collect();
    let bytes = std::mem::size_of_val(entries.as_ref())
        + entries
            .iter()
            .map(|symbol| symbol.kind.len() + symbol.name.len())
            .sum::<usize>();
    let mut cache = INDEX.lock().unwrap_or_else(|err| err.into_inner());
    if bytes <= LIMIT && !cache.entries.contains_key(&key) {
        while cache.bytes + bytes > LIMIT || cache.entries.len() >= 4096 {
            let Some((expired, size)) = cache.order.pop_front() else {
                break;
            };
            cache.entries.remove(&expired);
            cache.bytes -= size;
        }
        cache.entries.insert(key, entries.clone());
        cache.order.push_back((key, bytes));
        cache.bytes += bytes;
    }
    entries
}

#[derive(Default)]
pub(super) struct Analysis {
    groups: [VecDeque<Value>; 6],
    total: usize,
}

#[derive(Clone, Copy, serde::Serialize)]
#[serde(rename_all = "snake_case")]
enum Role {
    Definition,
    Implementation,
    Call,
    Test,
    Import,
    Reference,
}

impl Analysis {
    pub(super) fn collect(
        &mut self,
        view: &str,
        path: &str,
        text: &str,
        query: &Regex,
        limit: usize,
    ) {
        let js = javascript(Path::new(path));
        if view == "symbols" {
            let mut visit = |symbol: &Symbol| {
                if !query.is_match(&symbol.name) {
                    return;
                }
                self.total += 1;
                if self.groups[0].len() < limit {
                    self.groups[0].push_back(json!({"path":path,"line_number":symbol.line,"name":symbol.name,"kind":symbol.kind}));
                }
            };
            if text.len() <= 512 * 1024 {
                symbols(text, js).iter().for_each(visit);
            } else {
                for symbol in declarations(text, js) {
                    visit(&symbol);
                }
            }
            return;
        }
        let test = path.split('/').any(|part| {
            matches!(part, "tests" | "test" | "__tests__")
                || part.starts_with("test_")
                || [".test.", ".spec.", "_test."]
                    .iter()
                    .any(|marker| part.contains(marker))
        });
        for (index, line) in text.lines().enumerate() {
            let line = line.trim_start();
            let Some(found) = query.find(line) else {
                continue;
            };
            let role = if test {
                Role::Test
            } else if line.starts_with("//") || line.starts_with('#') {
                Role::Reference
            } else if line.starts_with("impl ")
                || line.starts_with("impl<")
                || line.contains(" implements ")
            {
                Role::Implementation
            } else if declaration(line, js).is_some_and(|(_, name)| query.is_match(name)) {
                Role::Definition
            } else if ["use ", "pub use ", "import ", "from ", "export {"]
                .iter()
                .any(|prefix| line.starts_with(prefix))
            {
                Role::Import
            } else if line[found.end()..].trim_start().starts_with('(') {
                Role::Call
            } else {
                Role::Reference
            };
            self.total += 1;
            let group = &mut self.groups[role as usize];
            if group.len() < limit {
                group.push_back(json!({"path":path,"line_number":index+1,"role":role}));
            }
        }
    }

    pub(super) fn finish(mut self, limit: usize) -> (Vec<Value>, usize) {
        let mut rows = Vec::new();
        while rows.len() < limit {
            let before = rows.len();
            for group in &mut self.groups {
                if let Some(row) = group.pop_front() {
                    rows.push(row);
                    if rows.len() == limit {
                        break;
                    }
                }
            }
            if rows.len() == before {
                break;
            }
        }
        (rows, self.total)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn project_analysis_cache_separates_language_modes() {
        let text = "let active = true;";
        let js = symbols(text, true);
        assert_eq!(js.len(), 1);
        assert!(Arc::ptr_eq(&js, &symbols(text, true)));
        assert!(symbols(text, false).is_empty());
    }
}
