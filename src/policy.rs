use crate::reader::Document;
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, de::DeserializeOwned};
use std::{
    collections::{HashMap, HashSet},
    fs,
    path::Path,
};

const MAX_RULES: usize = 256;
const MAX_MATCH_CHARS: usize = 128;
const MAX_REPLACEMENT_CHARS: usize = 256;
const MAX_SPOKEN_CHARS: usize = 1024;

pub fn apply(docs: &mut [Document], order: Option<&Path>, profile: Option<&Path>) -> Result<()> {
    let ranks = order.map(|path| read_order(docs, path)).transpose()?;
    if let Some(path) = profile {
        let profile: Profile = read_json(path, "pronunciation profile")?;
        let rules = profile.compile()?;
        if !rules.is_empty() {
            let spoken = docs
                .iter()
                .map(|doc| {
                    doc.chunks
                        .iter()
                        .map(|chunk| replace(&chunk.text, &rules))
                        .collect::<Result<Vec<_>>>()
                        .with_context(|| {
                            format!(
                                "applying pronunciation profile {} to {}",
                                profile.name,
                                doc.relative.display()
                            )
                        })
                })
                .collect::<Result<Vec<_>>>()?;
            for (doc, replacements) in docs.iter_mut().zip(spoken) {
                for (chunk, spoken) in doc.chunks.iter_mut().zip(replacements) {
                    chunk.text = spoken;
                }
            }
        }
    }
    if let Some(ranks) = ranks {
        docs.sort_by_cached_key(|doc| ranks[&path_key(&doc.relative)]);
    }
    Ok(())
}

fn read_json<T: DeserializeOwned>(path: &Path, label: &str) -> Result<T> {
    let text = fs::read_to_string(path)
        .with_context(|| format!("cannot read {label} {}", path.display()))?;
    serde_json::from_str(text.trim_start_matches('\u{feff}'))
        .with_context(|| format!("invalid {label} {}", path.display()))
}

fn path_key(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

fn read_order(docs: &[Document], path: &Path) -> Result<HashMap<String, usize>> {
    let entries: Vec<String> = read_json(path, "chapter order")?;
    ensure!(
        entries.len() == docs.len(),
        "chapter order must contain each selected Markdown path exactly once"
    );
    let mut expected: HashSet<_> = docs.iter().map(|doc| path_key(&doc.relative)).collect();
    let mut ranks = HashMap::new();
    for (rank, entry) in entries.into_iter().enumerate() {
        let name = entry.replace('\\', "/");
        ensure!(
            name.split('/')
                .all(|part| !matches!(part, "" | "." | "..") && !part.contains(':')),
            "chapter order path must be relative to the input root: {entry}"
        );
        ensure!(
            expected.remove(&name),
            "chapter order contains an unknown or duplicate Markdown path: {entry}"
        );
        ranks.insert(name, rank);
    }
    Ok(ranks)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Profile {
    version: u32,
    name: String,
    replacements: Vec<Replacement>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Replacement {
    from: String,
    to: String,
}

impl Profile {
    fn compile(&self) -> Result<HashMap<char, Vec<&Replacement>>> {
        ensure!(
            self.version == 1,
            "unsupported pronunciation profile version {}",
            self.version
        );
        ensure!(
            !self.name.trim().is_empty()
                && self.name.chars().count() <= 80
                && !self.name.chars().any(char::is_control),
            "pronunciation profile needs a name of up to 80 characters"
        );
        ensure!(
            self.replacements.len() <= MAX_RULES,
            "pronunciation profile exceeds {MAX_RULES} rules"
        );
        let mut seen = HashSet::new();
        let mut rules: HashMap<char, Vec<_>> = HashMap::new();
        for (index, rule) in self.replacements.iter().enumerate() {
            let number = index + 1;
            ensure!(
                rule.from.chars().any(char::is_alphanumeric)
                    && rule.from.chars().count() <= MAX_MATCH_CHARS
                    && !rule
                        .from
                        .chars()
                        .any(|c| c.is_whitespace() || c.is_control()),
                "pronunciation rule {number} needs a token of up to {MAX_MATCH_CHARS} characters"
            );
            ensure!(
                !rule.to.trim().is_empty()
                    && rule.to.trim() == rule.to
                    && rule.to.chars().count() <= MAX_REPLACEMENT_CHARS
                    && !rule.to.chars().any(char::is_control),
                "pronunciation rule {number} needs replacement text of up to {MAX_REPLACEMENT_CHARS} characters"
            );
            ensure!(
                seen.insert(&rule.from),
                "duplicate pronunciation token {}",
                rule.from
            );
            rules
                .entry(rule.from.chars().next().unwrap())
                .or_default()
                .push(rule);
        }
        for matching in rules.values_mut() {
            matching.sort_unstable_by_key(|rule| std::cmp::Reverse(rule.from.len()));
        }
        Ok(rules)
    }
}

fn token_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || matches!(c, '\u{0300}'..='\u{036f}')
}

fn replace(text: &str, rules: &HashMap<char, Vec<&Replacement>>) -> Result<String> {
    let mut output = String::with_capacity(text.len());
    let mut spoken_chars = 0;
    let mut offset = 0;
    let mut previous_is_token = false;
    while offset < text.len() {
        let remaining = &text[offset..];
        let first = remaining.chars().next().unwrap();
        let rule = (!previous_is_token)
            .then(|| rules.get(&first))
            .flatten()
            .and_then(|candidates| {
                candidates.iter().find(|rule| {
                    remaining
                        .strip_prefix(&rule.from)
                        .is_some_and(|rest| !rest.chars().next().is_some_and(token_char))
                })
            });
        if let Some(rule) = rule {
            output.push_str(&rule.to);
            spoken_chars += rule.to.chars().count();
            offset += rule.from.len();
            previous_is_token = rule.from.chars().next_back().is_some_and(token_char);
        } else {
            output.push(first);
            spoken_chars += 1;
            offset += first.len_utf8();
            previous_is_token = token_char(first);
        }
        ensure!(
            spoken_chars <= MAX_SPOKEN_CHARS,
            "pronunciation profile expansion exceeds {MAX_SPOKEN_CHARS} characters in a chunk"
        );
    }
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reader::Chunk;
    use std::path::PathBuf;

    fn document(path: &str, text: &str) -> Document {
        Document {
            relative: PathBuf::from(path),
            source: PathBuf::from(path),
            output: PathBuf::from(path).with_extension("wav"),
            warnings: Vec::new(),
            error: None,
            chunks: vec![Chunk {
                text: text.into(),
                pause_ms: 230,
                start: 2,
                end: 10,
            }],
        }
    }

    #[test]
    fn applies_order_and_literal_rules_without_cascading() -> Result<()> {
        let fixture = tempfile::tempdir()?;
        let order = fixture.path().join("order.json");
        let profile = fixture.path().join("profile.json");
        fs::write(&order, r#"["Über\\B.md","A.md"]"#)?;
        fs::write(
            &profile,
            r#"{
            "version": 1, "name": "lecture-de",
            "replacements": [
                {"from":"API","to":"C ++"},
                {"from":"API-GW","to":"Gateway"},
                {"from":"C","to":"See"}
            ]
        }"#,
        )?;
        let mut docs = [
            document("A.md", "Other unchanged paragraph."),
            document("Über/B.md", "API API-GW C. APIs X_API api API\u{301}."),
        ];
        apply(&mut docs, Some(&order), Some(&profile))?;
        assert_eq!(path_key(&docs[0].relative), "Über/B.md");
        assert_eq!(
            docs[0].chunks[0].text,
            "C ++ Gateway See. APIs X_API api API\u{301}."
        );
        assert_eq!((docs[0].chunks[0].start, docs[0].chunks[0].end), (2, 10));
        assert_eq!(docs[1].chunks[0].text, "Other unchanged paragraph.");
        Ok(())
    }

    #[test]
    fn refuses_incomplete_duplicate_or_escaping_order() -> Result<()> {
        let fixture = tempfile::tempdir()?;
        let order = fixture.path().join("order.json");
        let mut docs = [document("A.md", "Hello."), document("B.md", "World.")];
        for invalid in [
            r#"["B.md"]"#,
            r#"["B.md","B.md"]"#,
            r#"["B.md","../A.md"]"#,
            r#"["C:\\A.md","B.md"]"#,
        ] {
            fs::write(&order, invalid)?;
            assert!(apply(&mut docs, Some(&order), None).is_err());
            assert_eq!(path_key(&docs[0].relative), "A.md");
        }
        Ok(())
    }

    #[test]
    fn rejects_invalid_profiles_and_excessive_expansion_before_mutating_chunks() -> Result<()> {
        let fixture = tempfile::tempdir()?;
        let profile = fixture.path().join("profile.json");
        let mut docs = [document("A.md", "X"), document("B.md", &"X ".repeat(10))];
        for invalid in [
            serde_json::json!({"version":2,"name":"lecture","replacements":[]}),
            serde_json::json!({"version":1,"name":"lecture","replacements":[
                {"from":"X","to":"x"},{"from":"X","to":"y"}
            ]}),
            serde_json::json!({"version":1,"name":"lecture","replacements":[
                {"from":"X","to":"a".repeat(150)}
            ]}),
        ] {
            fs::write(&profile, serde_json::to_vec(&invalid)?)?;
            assert!(apply(&mut docs, None, Some(&profile)).is_err());
            assert_eq!(docs[0].chunks[0].text, "X");
        }
        Ok(())
    }
}
