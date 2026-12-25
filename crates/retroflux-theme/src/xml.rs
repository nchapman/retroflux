use std::collections::HashMap;
use std::fs;
use std::io::{self, Read};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use crate::{Error, Result};

const MAX_FILE: usize = 4 << 20;

#[derive(Debug)]
pub(crate) struct Files {
    pub root: PathBuf,
    cache: HashMap<PathBuf, Arc<Node>>,
    cached_bytes: usize,
    assets: HashMap<(PathBuf, String), (PathBuf, bool)>,
}

// Windows directory junctions can redirect traversal without being symlinks.
fn redirects(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    }
    #[cfg(not(windows))]
    meta.is_symlink()
}

impl Files {
    pub fn new(root: &Path) -> Result<Self> {
        let root = root
            .canonicalize()
            .map_err(|e| Error(format!("{}: {e}", root.display())))?;
        Ok(Self {
            root,
            cache: HashMap::new(),
            cached_bytes: 0,
            assets: HashMap::new(),
        })
    }

    // Check each ancestor, not just the final path: the leaf may not exist.
    // A dangling symlink must not be mistaken for an ordinary missing file.
    pub fn resolve(&self, base: &Path, input: &str) -> Result<PathBuf> {
        let unsafe_path = || Error(format!("unsafe path outside theme root: {input:?}"));
        if input.len() > 4096 || input.starts_with('~') || input.contains([':', '\0']) {
            return Err(unsafe_path());
        }
        let mut path = base.to_owned();
        let normalized = input.replace('\\', "/");
        for component in Path::new(&normalized).components() {
            match component {
                Component::CurDir => (),
                Component::ParentDir if path != self.root => {
                    path.pop();
                }
                Component::Normal(part) => {
                    path.push(part);
                    match path.symlink_metadata() {
                        Ok(meta) if redirects(&meta) => {
                            path = path.canonicalize().map_err(|_| unsafe_path())?;
                            if !path.starts_with(&self.root) {
                                return Err(unsafe_path());
                            }
                        }
                        Ok(_) => (),
                        Err(e) if e.kind() == io::ErrorKind::NotFound => (),
                        Err(e) => return Err(Error(format!("{}: {e}", path.display()))),
                    }
                }
                _ => return Err(unsafe_path()),
            }
        }
        Ok(path)
    }

    // Most systems share fonts, icons and backgrounds. Cache both path
    // confinement checks and missing-file results for this immutable theme.
    pub fn asset(&mut self, base: &Path, input: &str) -> Result<(PathBuf, bool)> {
        let key = (base.to_owned(), input.to_owned());
        if let Some(found) = self.assets.get(&key) {
            return Ok(found.clone());
        }
        let path = self.resolve(base, input)?;
        let exists = path.is_file();
        if self.assets.len() < 4096 && base.as_os_str().len() + input.len() < 1024 {
            self.assets.insert(key, (path.clone(), exists));
        }
        Ok((path, exists))
    }

    pub fn read(&mut self, path: &Path, root: &str) -> Result<Arc<Node>> {
        if let Some(doc) = self.cache.get(path) {
            return Ok(doc.clone());
        }
        let load = || -> io::Result<String> {
            if !path.metadata()?.is_file() {
                return Err(io::Error::other("expected regular XML file"));
            }
            let mut text = String::new();
            fs::File::open(path)?
                .take(MAX_FILE as u64 + 1)
                .read_to_string(&mut text)?;
            if text.len() > MAX_FILE {
                return Err(io::Error::other("XML file size limit exceeded"));
            }
            Ok(text)
        };
        let text = load().map_err(|e| Error(format!("{}: {e}", path.display())))?;
        let options = roxmltree::ParsingOptions {
            nodes_limit: 100_000,
            ..Default::default()
        };
        let xml = roxmltree::Document::parse_with_options(&text, options)
            .map_err(|e| Error(format!("{}: {e}", path.display())))?;
        let element = xml.root_element();
        if !element.has_tag_name(root) {
            return Err(Error(format!("{}: missing <{root}>", path.display())));
        }
        let lines: Vec<_> = text.match_indices('\n').map(|(i, _)| i).collect();
        let mut tree = Node::build(element, &lines, 0)
            .map_err(|e| Error(format!("{}: {e}", path.display())))?;
        // Include node overhead and bytes outside the root (e.g. comments)
        // in the per-compilation work budget as well as the cache budget.
        tree.bytes = text.len() + xml.descendants().count() * 128;
        let doc = Arc::new(tree);
        // Do not retain unbounded system-specific documents in a long-lived theme.
        if root == "theme" && self.cached_bytes < 32 << 20 && self.cache.len() < 2048 {
            self.cached_bytes += doc.bytes;
            self.cache.insert(path.to_owned(), doc.clone());
        }
        Ok(doc)
    }
}

/// Owned, whitespace/comment-free element tree shared by all compilations.
#[derive(Debug)]
pub(crate) struct Node {
    pub tag: String,
    pub text: String,
    pub children: Vec<Node>,
    pub line: usize,
    pub bytes: usize,
    attrs: Vec<(String, String)>,
}

impl Node {
    fn build(node: roxmltree::Node<'_, '_>, lines: &[usize], depth: usize) -> Result<Self> {
        if depth > 48 {
            return Err(Error("XML nesting limit exceeded".into()));
        }
        let range = node.range();
        let text = node
            .children()
            .filter(|c| c.is_text())
            .filter_map(|c| c.text())
            .find(|t| !t.trim_matches([' ', '\t', '\n', '\r']).is_empty())
            .unwrap_or_default();
        Ok(Self {
            tag: node.tag_name().name().into(),
            text: text.into(),
            line: lines.partition_point(|&i| i < range.start) + 1,
            bytes: range.len(),
            attrs: node
                .attributes()
                .map(|a| (a.name().into(), a.value().into()))
                .collect(),
            children: node
                .children()
                .filter(|c| c.is_element())
                .map(|c| Self::build(c, lines, depth + 1))
                .collect::<Result<_>>()?,
        })
    }
    pub fn attr(&self, key: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }
    pub fn named<'a>(&'a self, tag: &'a str) -> impl Iterator<Item = &'a Self> {
        self.children.iter().filter(move |c| c.tag == tag)
    }
    pub fn child(&self, tag: &str) -> Option<&Self> {
        self.children.iter().find(|c| c.tag == tag)
    }
    pub fn value(&self, tag: &str) -> &str {
        self.child(tag).map_or("", |n| n.text.as_str())
    }
}

pub(crate) fn words(names: &str) -> impl Iterator<Item = &str> {
    names
        .split([',', ' ', '\t', '\n', '\r'])
        .filter(|s| !s.is_empty())
}
