use std::{
    collections::HashSet,
    fs,
    ops::Range,
    path::{Component, Path, PathBuf},
};

use anyhow::{Context, Result, bail};
use pulldown_cmark::{Event, LinkType, Options, Parser, Tag, TagEnd};
use serde::Serialize;

const MAX_CHARS: usize = 480;
const FIRST_CHUNK_CHARS: usize = 260;
const PARAGRAPH_PAUSE_MS: u32 = 230;
const HEADING_PAUSE_MS: u32 = 360;
const CHUNK_PAUSE_MS: u32 = 90;

#[derive(Debug, Serialize)]
pub struct Chunk {
    pub text: String,
    pub pause_ms: u32,
    pub start: usize,
    pub end: usize,
}

#[derive(Debug, Serialize)]
pub struct Document {
    pub source: PathBuf,
    pub relative: PathBuf,
    pub output: PathBuf,
    pub chunks: Vec<Chunk>,
    pub warnings: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

pub fn discover(
    input: &Path,
    recursive: bool,
    out_dir: Option<&Path>,
    cache_dir: &Path,
) -> Result<Vec<Document>> {
    let input = absolute(input)?;
    let out_dir = out_dir.map(absolute).transpose()?;
    let cache_dir = absolute(cache_dir)?;
    let metadata =
        fs::metadata(&input).with_context(|| format!("cannot access {}", input.display()))?;
    let (root, mut sources) = if metadata.is_file() {
        if !is_markdown(&input) {
            bail!("expected a .md or .markdown file: {}", input.display());
        }
        let parent = input.parent().context("input file has no parent")?;
        (parent.to_path_buf(), vec![input])
    } else if metadata.is_dir() {
        let excluded = [out_dir.as_deref(), Some(cache_dir.as_path())]
            .into_iter()
            .flatten()
            .map(windows_path_key)
            .collect();
        let mut sources = Vec::new();
        collect_files(&input, recursive, &excluded, &mut sources)?;
        (input, sources)
    } else {
        bail!("input is not a file or directory: {}", input.display());
    };

    sources.sort_by_cached_key(|source| {
        source
            .strip_prefix(&root)
            .expect("discovered a path below the input root")
            .to_string_lossy()
            .replace('\\', "/")
    });
    if sources.is_empty() {
        bail!("no Markdown files found in {}", root.display());
    }
    let mut output_names = HashSet::new();
    let mut documents = Vec::new();
    for source in sources {
        let relative = source.strip_prefix(&root)?.to_owned();
        let output = out_dir
            .as_ref()
            .unwrap_or(&root)
            .join(&relative)
            .with_extension("wav");
        if !output_names.insert(windows_path_key(&output)) {
            bail!("multiple Markdown files map to output {}", output.display());
        }
        let mut document = Document {
            source,
            relative,
            output,
            chunks: Vec::new(),
            warnings: Vec::new(),
            error: None,
        };
        match fs::read_to_string(&document.source) {
            Ok(text) => (document.chunks, document.warnings) = narration(&text),
            Err(error) => document.error = Some(format!("cannot read Markdown as UTF-8: {error}")),
        }
        documents.push(document);
    }
    Ok(documents)
}

fn absolute(path: &Path) -> Result<PathBuf> {
    let mut normalized = PathBuf::new();
    for component in std::path::absolute(path)?.components() {
        match component {
            Component::ParentDir => {
                normalized.pop();
            }
            Component::CurDir => {}
            _ => normalized.push(component.as_os_str()),
        }
    }
    Ok(normalized)
}

fn windows_path_key(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/").to_lowercase()
}

fn is_markdown(path: &Path) -> bool {
    path.extension().is_some_and(|extension| {
        extension.eq_ignore_ascii_case("md") || extension.eq_ignore_ascii_case("markdown")
    })
}

fn collect_files(
    directory: &Path,
    recursive: bool,
    excluded: &HashSet<String>,
    files: &mut Vec<PathBuf>,
) -> Result<()> {
    let entries = fs::read_dir(directory)
        .with_context(|| format!("cannot read directory {}", directory.display()))?;
    for entry in entries {
        let entry = entry?;
        let path = entry.path();
        if entry.file_name().to_string_lossy().starts_with('.') {
            continue;
        }
        let metadata = fs::symlink_metadata(&path)
            .with_context(|| format!("cannot inspect {}", path.display()))?;
        if metadata.is_symlink() || hidden_or_reparse(&metadata) {
            continue;
        }
        if metadata.is_file() && is_markdown(&path) {
            files.push(path);
        } else if recursive && metadata.is_dir() && !excluded.contains(&windows_path_key(&path)) {
            collect_files(&path, recursive, excluded, files)?;
        }
    }
    Ok(())
}

#[cfg(windows)]
fn hidden_or_reparse(metadata: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    const HIDDEN: u32 = 0x2;
    const REPARSE_POINT: u32 = 0x400;
    metadata.file_attributes() & (HIDDEN | REPARSE_POINT) != 0
}

#[cfg(not(windows))]
fn hidden_or_reparse(_: &fs::Metadata) -> bool {
    false
}

#[derive(Default)]
struct Narration {
    chunks: Vec<Chunk>,
    warnings: Vec<String>,
    block: String,
    span: Option<Range<usize>>,
}

impl Narration {
    fn append(&mut self, text: &str, span: Range<usize>) {
        self.block.push_str(text);
        let current = self.span.get_or_insert_with(|| span.clone());
        current.end = span.end;
    }

    fn warn(&mut self, message: &str) {
        if !self.warnings.iter().any(|warning| warning == message) {
            self.warnings.push(message.to_owned());
        }
    }

    fn finish_block(&mut self, pause_ms: u32) {
        let Some(span) = self.span.take() else { return };
        let normalized = self.block.split_whitespace().collect::<Vec<_>>().join(" ");
        self.block.clear();
        let mut text = normalized.as_str();
        while !text.is_empty() {
            let limit = if self.chunks.is_empty() {
                FIRST_CHUNK_CHARS
            } else {
                MAX_CHARS
            };
            let end = segment_end(text, limit);
            let spoken = text[..end].trim_end();
            text = text[end..].trim_start();
            self.chunks.push(Chunk {
                text: spoken.to_owned(),
                pause_ms: if text.is_empty() {
                    pause_ms
                } else {
                    CHUNK_PAUSE_MS
                },
                // Inline markup makes the mapping non-contiguous. Keep the original block span.
                start: span.start,
                end: span.end,
            });
        }
    }
}

fn narration(source: &str) -> (Vec<Chunk>, Vec<String>) {
    let markdown = source.strip_prefix('\u{feff}').unwrap_or(source);
    let bom_bytes = source.len() - markdown.len();
    let options = Options::ENABLE_TABLES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_FOOTNOTES
        | Options::ENABLE_YAML_STYLE_METADATA_BLOCKS
        | Options::ENABLE_PLUSES_DELIMITED_METADATA_BLOCKS;
    let mut narration = Narration::default();
    let mut skipped = Vec::new();
    for (event, span) in Parser::new_ext(markdown, options).into_offset_iter() {
        if let Event::Start(ref tag) = event {
            let omission = match tag {
                Tag::CodeBlock(_) => Some("Code blocks omitted"),
                Tag::MetadataBlock(_) => Some("Frontmatter omitted"),
                Tag::HtmlBlock => Some("Raw HTML omitted"),
                Tag::Table(_) => Some("Tables omitted"),
                Tag::Image { .. } => Some("Images omitted"),
                Tag::Link {
                    link_type: LinkType::Autolink,
                    ..
                } => Some("Bare URLs omitted"),
                Tag::FootnoteDefinition(_) => Some("Footnotes omitted"),
                _ => None,
            };
            if let Some(warning) = omission {
                narration.warn(warning);
                skipped.push(tag.to_end());
                continue;
            }
        }
        if let Some(last) = skipped.last() {
            if matches!(&event, Event::End(end) if end == last) {
                skipped.pop();
            }
            continue;
        }
        let span = span.start + bom_bytes..span.end + bom_bytes;
        match event {
            Event::Text(text) | Event::Code(text) => narration.append(&text, span),
            Event::SoftBreak | Event::HardBreak => narration.append(" ", span),
            Event::InlineHtml(_) | Event::Html(_) => narration.warn("Raw HTML omitted"),
            Event::FootnoteReference(_) => narration.warn("Footnotes omitted"),
            Event::Start(Tag::Paragraph | Tag::Item | Tag::List(_) | Tag::Heading { .. })
            | Event::End(TagEnd::Paragraph | TagEnd::Item | TagEnd::List(_)) => {
                narration.finish_block(PARAGRAPH_PAUSE_MS)
            }
            Event::End(TagEnd::Heading(_)) => narration.finish_block(HEADING_PAUSE_MS),
            _ => {}
        }
    }
    narration.finish_block(PARAGRAPH_PAUSE_MS);
    if narration.chunks.is_empty() {
        narration.warn("No speakable text");
    }
    (narration.chunks, narration.warnings)
}

fn segment_end(text: &str, limit: usize) -> usize {
    let Some((cutoff, _)) = text.char_indices().nth(limit) else {
        return text.len();
    };
    let mut sentence_boundary = 0;
    let mut word_boundary = 0;
    let mut previous = ' ';
    for (offset, ch) in text
        .char_indices()
        .take_while(|(offset, _)| *offset <= cutoff)
    {
        if ch.is_whitespace() {
            word_boundary = offset;
            if matches!(previous, '.' | '!' | '?') {
                sentence_boundary = offset;
            }
        }
        previous = ch;
    }
    if sentence_boundary > 0 {
        sentence_boundary
    } else if word_boundary > 0 {
        word_boundary
    } else {
        cutoff
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_spoken_blocks_in_source_order() {
        let source = "\u{feff}---\r\nprivate: hidden\r\n---\r\n# Hörprobe\r\n\r\n- Öffne [`API`](https://example.com).\r\n- A second item.\r\n\r\n```rust\r\nnever_speak();\r\n```\r\n\r\n| hidden |\r\n| -- |\r\n| cells |\r\n\r\n![skipped picture](photo.jpg)\r\n";
        let (chunks, warnings) = narration(source);
        let text: Vec<_> = chunks.iter().map(|chunk| chunk.text.as_str()).collect();
        assert_eq!(text, ["Hörprobe", "Öffne API.", "A second item."]);
        assert!(chunks[0].start > 3);
        assert!(chunks[0].pause_ms > chunks[1].pause_ms);
        assert_eq!(warnings.len(), 4);
    }

    #[test]
    fn bounds_chunks_without_breaking_utf8() {
        let source = format!("{} {}", "Dies ist ein Satz. ".repeat(50), "ä".repeat(600));
        let (chunks, _) = narration(&source);
        assert!(chunks.len() > 3);
        assert!(
            chunks
                .iter()
                .all(|chunk| chunk.text.chars().count() <= MAX_CHARS)
        );
        assert!(chunks[0].text.ends_with('.'));
    }

    #[test]
    fn discovers_visible_markdown_and_keeps_read_errors() -> anyhow::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let output = root.join("Ausgabe");
        let cache = root.join("cache");
        for dir in [
            &output,
            &cache,
            &root.join("Übungen"),
            &root.join(".hidden"),
        ] {
            fs::create_dir(dir)?;
            fs::write(dir.join("note.md"), "Some text.")?;
        }
        fs::write(root.join("z.MARKDOWN"), b"\xff")?;
        fs::write(root.join("A.md"), "A note.")?;
        let flat = discover(root, false, Some(&output), &cache)?;
        assert_eq!(flat.len(), 2);
        let documents = discover(root, true, Some(&output), &cache)?;
        assert_eq!(documents.len(), 3);
        assert_eq!(documents[0].relative, Path::new("A.md"));
        assert!(documents[1].error.is_some());
        assert!(
            documents[2]
                .output
                .ends_with(Path::new("Ausgabe").join("Übungen").join("note.wav"))
        );
        Ok(())
    }

    #[test]
    fn rejects_duplicate_output_names() -> anyhow::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        fs::write(root.join("Note.md"), "One.")?;
        fs::write(root.join("note.markdown"), "Two.")?;
        assert!(discover(root, false, None, &root.join("cache")).is_err());
        Ok(())
    }
}
