//! Sparse updates per ES-DE 0b2897d (MIT), GamelistFileParser.cpp's
//! addFileDataNode and MetaData.cpp's appendToXML. Unlike a DOM save, splice
//! only changed byte ranges so unrelated XML survives verbatim.

use super::stream::{invalid, walk};
use super::*;
use quick_xml::{escape::escape, events::Event};
use std::io::{BufRead, Read, Seek, Write};
use std::ops::Range;

pub(crate) struct Edit<'a> {
    pub path: &'a Path,
    pub folder: bool,
    pub fields: Vec<(&'static str, String)>,
    // Resolved from the source record during the splice; verification then
    // checks the absolute value, just like every other field.
    pub increment: Option<(&'static str, u64)>,
}

type Patch = (Range<u64>, String);

fn checked_text(text: &str) -> io::Result<()> {
    if text.len() as u64 >= stream::MAX_TOKEN || !text.chars().all(stream::valid_char) {
        return Err(invalid("invalid or oversized gamelist text"));
    }
    Ok(())
}

fn default_name(path: &Path, folder: bool) -> io::Result<&str> {
    if folder {
        path.file_name()
    } else {
        crate::content_stem(path)
    }
    .and_then(|name| name.to_str())
    .ok_or_else(|| invalid("invalid gamelist filename"))
}

#[derive(Default)]
struct Field {
    start: Range<u64>,
    end: Range<u64>,
    attributes: bool,
    markup: bool,
    duplicate: bool,
    non_default: bool,
    counter: Option<u64>,
}

// A path can come last. Keep offsets, not the record's XML or a list of
// arbitrary extension fields, while waiting to learn whether it's a target.
#[derive(Default)]
struct Entry {
    start: u64,
    keep: bool,
    paths: usize,
    target: Option<usize>,
    name: String,
    field: Field,
    fields: [Option<Field>; FIELDS.len()],
}

impl Entry {
    fn finish_field(&mut self, key: &str, value: &str, folder: bool, end: Range<u64>) {
        let mut field = std::mem::take(&mut self.field);
        self.keep |= field.attributes || field.markup;
        if key == "path" {
            self.paths += 1;
        } else if let Some(index) = field_index(key, folder) {
            field.end = end;
            field.duplicate = self.fields[index].is_some();
            self.keep |= field.duplicate;
            if key == "name" {
                self.name = value.to_owned();
            } else {
                field.non_default = !value.is_empty() && value != FIELDS[index].1;
                if matches!(key, "playcount" | "playtime") {
                    field.counter = if value.is_empty() {
                        Some(0)
                    } else {
                        value.parse().ok()
                    };
                }
            }
            self.fields[index] = Some(field);
        } else {
            self.keep = true;
        }
    }

    fn edit_fields(&mut self, edit: &mut Edit<'_>, patches: &mut Vec<Patch>) -> io::Result<String> {
        if let Some((key, delta)) = edit.increment.take() {
            let index = field_index(key, edit.folder).ok_or_else(|| invalid("invalid counter"))?;
            let value = self.fields[index]
                .as_ref()
                .map_or(Some(0), |field| field.counter)
                .and_then(|n| n.checked_add(delta))
                .ok_or_else(|| invalid(format!("invalid or overflowing {key}")))?;
            edit.fields.push((key, value.to_string()));
        }
        let mut append = String::new();
        for &(key, ref value) in &edit.fields {
            checked_text(value)?;
            let index =
                field_index(key, edit.folder).ok_or_else(|| invalid("invalid gamelist field"))?;
            let remove = value == FIELDS[index].1;
            self.keep |= !remove;
            if let Some(field) = self.fields[index].take() {
                if field.duplicate || field.markup || (remove && field.attributes) {
                    return Err(invalid(format!("cannot safely edit gamelist field {key}")));
                }
                let patch = if remove {
                    (field.start.start..field.end.end, String::new())
                } else if field.end.is_empty() {
                    // Expand <field .../> without reserializing its attributes.
                    (
                        field.end.end - 2..field.end.end,
                        format!(">{}</{key}>", escape(value)),
                    )
                } else {
                    (field.start.end..field.end.start, escape(value).into_owned())
                };
                patches.push(patch);
            } else if !remove {
                append.push_str(&format!("<{key}>{}</{key}>", escape(value)));
            }
        }
        Ok(append)
    }

    fn update(
        mut self,
        edit: &mut Edit<'_>,
        end: Range<u64>,
        patches: &mut Vec<Patch>,
    ) -> io::Result<bool> {
        let before = patches.len();
        let append = self.edit_fields(edit, patches)?;
        if !self.keep
            && !self.fields.iter().flatten().any(|f| f.non_default)
            && (self.name.is_empty() || self.name == default_name(edit.path, edit.folder)?)
        {
            patches.truncate(before);
            patches.push((self.start..end.end, String::new()));
            return Ok(false);
        }
        if !append.is_empty() {
            patches.push((end.start..end.start, append));
        }
        patches[before..].sort_by_key(|(range, _)| range.start);
        Ok(true)
    }
}

pub(crate) fn rewrite(
    source: Option<fs::File>,
    output: &mut impl Write,
    system_root: &Path,
    edits: &mut [Edit<'_>],
) -> io::Result<()> {
    if let Some(file) = source {
        let meta = file.metadata()?;
        if !meta.is_file() || meta.len() > MAX_BYTES {
            return Err(invalid("expected a regular gamelist of at most 96 MiB"));
        }
        if meta.len() != 0 {
            return splice(BufReader::new(file), output, system_root, edits);
        }
    }
    splice(
        io::Cursor::new(b"<gameList/>\n"),
        output,
        system_root,
        edits,
    )
}

fn splice(
    mut input: impl BufRead + Seek,
    output: &mut impl Write,
    system_root: &Path,
    edits: &mut [Edit<'_>],
) -> io::Result<()> {
    input.rewind()?;
    let targets: HashMap<_, _> = edits
        .iter()
        .enumerate()
        .map(|(i, edit)| ((edit.path, edit.folder), i))
        .collect();
    let mut seen = vec![false; edits.len()];
    let mut patches = Vec::new();
    let mut entry = Entry::default();
    let mut close = 0..0;
    let mut entries = 0;
    let mut longest = 0;
    let mut bracket = false;
    // quick-xml strips the UTF-8 BOM without advancing buffer_position.
    let bom = if input.fill_buf()?.starts_with(b"\xef\xbb\xbf") {
        3
    } else {
        0
    };
    walk(&mut input, |folder, depth, event, span, value| {
        if depth <= 2
            && let Event::Text(text) = event
        {
            longest = longest.max(text.len() as u64);
            bracket |= text.ends_with(b"]");
        }
        let Some(folder) = folder else {
            if depth == 1 && matches!(event, Event::End(end) if end.as_ref() == b"gameList") {
                close = span;
            }
            return Ok(());
        };
        match (depth, event) {
            (2, Event::Start(start)) => {
                entries += 1;
                entry = Entry {
                    start: span.start,
                    keep: start.attributes().next().is_some(),
                    ..Entry::default()
                };
            }
            (3, Event::Start(start)) => {
                entry.field.start = span;
                entry.field.attributes = start.attributes().next().is_some();
            }
            (3, Event::End(end)) => {
                let key = std::str::from_utf8(end).map_err(invalid)?;
                entry.finish_field(key, value, folder, span);
                if key == "path"
                    && let Some(path) = relative_key(value, system_root)
                    && let Some(&index) = targets.get(&(path.as_path(), folder))
                {
                    entry.target = Some(index);
                }
            }
            (2, Event::End(_)) => {
                if let Some(index) = entry.target {
                    if entry.paths != 1 || seen[index] {
                        return Err(invalid("ambiguous gamelist path"));
                    }
                    seen[index] = true;
                    let retained =
                        std::mem::take(&mut entry).update(&mut edits[index], span, &mut patches)?;
                    if !retained {
                        entries -= 1;
                    }
                }
            }
            (2, Event::Text(text)) if text.iter().all(u8::is_ascii_whitespace) => (),
            (2, _) => entry.keep = true,
            (3, Event::Text(_) | Event::CData(_) | Event::GeneralRef(_)) => (),
            _ => entry.field.markup = true,
        }
        Ok(())
    })?;
    let original = input.stream_position()?;
    append_new(edits, seen, entries, close, &mut patches)?;
    let mut size = original;
    for (range, replacement) in &patches {
        size = size - (range.end - range.start) + replacement.len() as u64;
    }
    if size > MAX_BYTES {
        return Err(invalid("gamelist too large"));
    }
    // Deletion can merge adjacent text nodes. Normal indentation can't
    // form a forbidden sequence or hit the token limit; avoid rescanning it.
    let deletions = patches.iter().filter(|(_, text)| text.is_empty()).count() as u64;
    if deletions != 0 && (bracket || longest * (deletions + 1) >= stream::MAX_TOKEN) {
        check_joins(&mut input, &patches)?;
    }
    input.rewind()?;
    let mut position = 0;
    for (range, replacement) in patches {
        let removed = range.end - range.start;
        let count = bom + range.start - position;
        if io::copy(&mut (&mut input).take(count), output)? != count {
            return Err(invalid("truncated gamelist"));
        }
        input.seek_relative(removed as i64)?;
        position = bom + range.end;
        output.write_all(replacement.as_bytes())?;
    }
    let remaining = original - position;
    if io::copy(&mut input.take(remaining + 1), output)? != remaining {
        return Err(invalid("gamelist changed while saving"));
    }
    Ok(())
}

fn append_new(
    edits: &mut [Edit<'_>],
    seen: Vec<bool>,
    mut entries: usize,
    close: Range<u64>,
    patches: &mut Vec<Patch>,
) -> io::Result<()> {
    let mut additions = String::new();
    for (edit, seen) in edits.iter_mut().zip(seen) {
        if seen {
            continue;
        }
        let (path, folder) = (edit.path, edit.folder);
        let fields = Entry::default().edit_fields(edit, patches)?;
        if !fields.is_empty() {
            entries += 1;
            if entries > stream::MAX_ENTRIES {
                return Err(invalid("too many gamelist entries"));
            }
            let tag = if folder { "folder" } else { "game" };
            let name = if edit.fields.iter().any(|(key, _)| *key == "name") {
                String::new()
            } else {
                format!("<name>{}</name>", escape(default_name(path, folder)?))
            };
            let path = path
                .to_str()
                .ok_or_else(|| invalid("invalid gamelist path"))?
                .replace('\\', "/");
            let path = format!("./{path}");
            checked_text(&path)?;
            additions.push_str(&format!(
                "<{tag}><path>{}</path>{name}{fields}</{tag}>",
                escape(&path)
            ));
            if additions.len() as u64 > MAX_BYTES {
                return Err(invalid("gamelist too large"));
            }
        }
    }
    if !additions.is_empty() {
        if close.is_empty() {
            patches.push((
                close.start - 2..close.start,
                format!(">{additions}</gameList>"),
            ));
        } else {
            patches.push((close.start..close.start, additions));
        }
    }
    Ok(())
}

fn check_joins(mut input: impl BufRead + Seek, patches: &[Patch]) -> io::Result<()> {
    input.rewind()?;
    let mut deleted = patches
        .iter()
        .filter(|(_, text)| text.is_empty())
        .peekable();
    let mut joined = Vec::new();
    walk(input, |_, depth, event, span, _| {
        if span.is_empty() {
            return Ok(());
        }
        while deleted.peek().is_some_and(|(r, _)| r.end <= span.start) {
            deleted.next();
        }
        if deleted.peek().is_some_and(|(r, _)| r.start <= span.start) {
            return Ok(());
        }
        if depth <= 2
            && let Event::Text(text) = event
        {
            let boundary = joined.len().saturating_sub(2);
            joined.extend_from_slice(text);
            if joined.len() as u64 >= stream::MAX_TOKEN
                || joined[boundary..].windows(3).any(|s| s == b"]]>")
            {
                return Err(invalid("unsafe gamelist text after deletion"));
            }
        } else {
            joined.clear();
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests;
