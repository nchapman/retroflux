//! Read one field at a time. Whitespace between elements never enters the
//! index or counts against an artificial XML node limit.

use super::*;
use quick_xml::events::{BytesStart, Event};
use quick_xml::{Reader, XmlVersion, escape::resolve_xml_entity};
use std::io::BufRead;
use std::ops::Range;

pub(super) const MAX_TOKEN: u64 = 1024 * 1024;
pub(super) const MAX_ENTRIES: usize = 100_000;
const MAX_DEPTH: usize = 32;

pub(super) fn invalid(message: impl std::fmt::Display) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.to_string())
}

// First direct child wins even if empty. Stage only non-default field text,
// then pack in declaration order regardless of the input order.
#[derive(Default)]
pub(super) struct Record {
    path: Option<PathBuf>,
    saw_path: bool,
    text: String,
    fields: [Option<Range<usize>>; FIELDS.len()],
}

impl Record {
    fn field(&mut self, key: &str, value: &str, folder: bool, root: &Path) {
        if key == "path" && !self.saw_path {
            self.saw_path = true;
            self.path = relative_key(value, root);
        } else if let Some(i) = field_index(key, folder) {
            self.insert(i, value);
        }
    }

    // The display index ignores duplicates; automatic editing must detect them.
    pub(super) fn insert(&mut self, i: usize, value: &str) -> bool {
        if self.fields[i].is_some() {
            return false;
        }
        let start = self.text.len();
        if value != FIELDS[i].1 {
            self.text.push_str(value);
        }
        self.fields[i] = Some(start..self.text.len());
        true
    }

    pub(super) fn metadata(&self, folder: bool) -> Metadata {
        let values = (!self.text.is_empty()).then(|| {
            let mut text = String::with_capacity(self.text.len());
            let ends = std::array::from_fn(|i| {
                if let Some(range) = &self.fields[i] {
                    text.push_str(&self.text[range.clone()]);
                }
                text.len() as u32
            });
            Arc::new(Values {
                text: text.into_boxed_str(),
                ends,
            })
        });
        Metadata { folder, values }
    }

    fn finish(
        &mut self,
        folder: bool,
        include: &impl Fn(&Path, bool) -> bool,
    ) -> Option<(PathBuf, Metadata)> {
        // Verification still validates every event, but shouldn't allocate
        // another packed description for each unrelated game on the card.
        let item = self
            .path
            .take()
            .filter(|path| include(path, folder))
            .map(|path| (path, self.metadata(folder)));
        self.saw_path = false;
        self.clear_fields();
        item
    }

    pub(super) fn clear_fields(&mut self) {
        self.text.clear();
        self.fields.fill(None);
    }
}

// Pugixml's text() returns the first direct text node. Entity references
// belong to the same node, but a comment, element or CDATA starts another.
#[derive(Default)]
struct Text {
    value: String,
    complete: bool,
    explicit: bool,
    #[cfg(feature = "sqlite-catalog")]
    shallow: bool,
}

impl Text {
    fn depth(&self) -> usize {
        // System settings can be one level above ordinary metadata fields.
        #[cfg(feature = "sqlite-catalog")]
        if self.shallow {
            return 2;
        }
        3
    }

    fn boundary(&mut self) {
        if self.complete {
            return;
        }
        if !self.explicit && self.value.trim_ascii().is_empty() {
            self.value.clear();
        } else {
            self.complete = true;
        }
    }

    fn append(&mut self, depth: usize, value: &str) -> io::Result<()> {
        if depth == 0 && !value.trim().is_empty() {
            return Err(invalid("unexpected gamelist text"));
        }
        if depth == self.depth() && !self.complete {
            if self.value.len() + value.len() > MAX_TOKEN as usize {
                return Err(invalid("gamelist field exceeds 1 MiB"));
            }
            self.value.push_str(value);
        }
        Ok(())
    }
}

pub(super) fn valid_char(ch: char) -> bool {
    matches!(ch, '\t' | '\n' | '\r' | ' '..='\u{d7ff}' | '\u{e000}'..='\u{fffd}' | '\u{10000}'..)
}

fn validate_start(start: &BytesStart<'_>) -> io::Result<()> {
    let name = start.name();
    let name = name.as_ref();
    if name.len() > 256
        || !matches!(name.first(), Some(b'a'..=b'z' | b'A'..=b'Z' | b'_' | 128..))
        || !name
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-' | b':' | 128..))
    {
        return Err(invalid("invalid gamelist element name"));
    }
    // The index doesn't need attributes, but still reject malformed ones.
    for (i, attribute) in start.attributes().enumerate() {
        let attribute = attribute.map_err(invalid)?;
        if i >= 64 || attribute.key.as_ref() == b"xmlns" {
            return Err(invalid("unsupported gamelist attributes"));
        }
        attribute
            .normalized_value(XmlVersion::Implicit1_0)
            .map_err(invalid)?;
    }
    Ok(())
}

#[derive(Default)]
struct Parser {
    seen_list: bool,
    in_list: bool,
    depth: usize,
    entries: usize,
    folder: Option<bool>,
    text: Text,
}

impl Parser {
    fn start(&mut self, name: &[u8]) -> io::Result<()> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return Err(invalid("gamelist nested too deeply"));
        }
        #[cfg(feature = "sqlite-catalog")]
        if self.depth == 2 {
            self.text.shallow = matches!(
                (self.in_list, name),
                (false, b"label") | (true, b"launchOnOtherScreen")
            );
        }
        match self.depth {
            1 if name == b"gameList" && !self.seen_list => {
                self.seen_list = true;
                self.in_list = true;
            }
            // ES-DE also writes alternativeEmulator as a sibling of gameList.
            1 if name != b"alternativeEmulator" => {
                return Err(invalid("unexpected gamelist content"));
            }
            2 if self.in_list && matches!(name, b"game" | b"folder") => {
                self.entries += 1;
                if self.entries > MAX_ENTRIES {
                    return Err(invalid("too many gamelist entries"));
                }
                self.folder = Some(name == b"folder");
            }
            depth if depth == self.text.depth() => {
                self.text.value.clear();
                self.text.complete = false;
                self.text.explicit = false;
            }
            depth if depth == self.text.depth() + 1 => self.text.boundary(),
            _ => (),
        }
        Ok(())
    }

    fn end(&mut self) {
        match self.depth {
            1 => self.in_list = false,
            2 => self.folder = None,
            _ => (),
        }
        self.depth -= 1;
    }
}

impl Gamelist {
    pub(super) fn parse(input: impl BufRead, system_root: &Path) -> io::Result<Self> {
        Self::from_records(records(input, system_root, |_, _| true))
    }

    pub(super) fn from_records(
        records: impl Iterator<Item = io::Result<(PathBuf, Metadata)>>,
    ) -> io::Result<Self> {
        let mut list = Self::default();
        for item in records {
            let (path, metadata) = item?;
            let entries = if metadata.folder {
                &mut list.folders
            } else {
                &mut list.games
            };
            entries.insert(path, metadata);
        }
        Ok(list)
    }
}

// The decoder yields owned records, not XML events. A later malformed record
// fails the index as a whole, so hidden entries cannot leak into a listing.
pub(super) fn records(
    input: impl BufRead,
    system_root: &Path,
    include: impl Fn(&Path, bool) -> bool,
) -> impl Iterator<Item = io::Result<(PathBuf, Metadata)>> {
    records_with(input, system_root, include, |_, _, _| {})
}

pub(super) fn records_with(
    input: impl BufRead,
    system_root: &Path,
    include: impl Fn(&Path, bool) -> bool,
    mut envelope: impl FnMut(usize, &Event<'_>, &str),
) -> impl Iterator<Item = io::Result<(PathBuf, Metadata)>> {
    let mut record = Record::default();
    stream(input, move |folder, depth, event, _, value| {
        if folder.is_none() {
            envelope(depth, event, value);
        }
        if let (Some(folder), Event::End(end)) = (folder, event) {
            match depth {
                3 => record.field(
                    std::str::from_utf8(end).map_err(invalid)?,
                    value,
                    folder,
                    system_root,
                ),
                2 => return Ok(record.finish(folder, &include)),
                _ => (),
            }
        }
        Ok(None)
    })
}

// Depth includes the element for both start and end events. An expanded
// empty element has a zero-length end span. Field text is ready at its end.
pub(super) fn walk(
    input: impl BufRead,
    mut visit: impl FnMut(Option<bool>, usize, &Event<'_>, Range<u64>, &str) -> io::Result<()>,
) -> io::Result<()> {
    stream::<()>(input, |folder, depth, event, span, value| {
        visit(folder, depth, event, span, value)?;
        Ok(None)
    })
    .try_for_each(|result| result)
}

fn stream<T>(
    input: impl BufRead,
    mut visit: impl FnMut(Option<bool>, usize, &Event<'_>, Range<u64>, &str) -> io::Result<Option<T>>,
) -> impl Iterator<Item = io::Result<T>> {
    let mut reader = Reader::from_reader(input.take(MAX_TOKEN + 1));
    reader.config_mut().expand_empty_elements = true;
    reader.config_mut().check_comments = true;
    let mut state = Parser::default();
    let mut buf = Vec::new();
    let mut next = move || loop {
        buf.clear();
        // Bound the read itself, not just the resulting buffer: a missing
        // closing delimiter must not allocate the remainder of the file.
        reader.get_mut().set_limit(MAX_TOKEN + 1);
        let start = reader.buffer_position();
        let event = reader.read_event_into(&mut buf).map_err(invalid)?;
        if reader.get_ref().limit() == 0 || reader.buffer_position() > MAX_BYTES {
            return Err(invalid("gamelist exceeds token or document limit"));
        }
        let raw = std::str::from_utf8(&event).map_err(invalid)?;
        if !raw.chars().all(valid_char) {
            return Err(invalid("invalid XML character"));
        }
        let depth = state.depth;
        match event {
            Event::Start(ref start) => {
                validate_start(start)?;
                state.start(start.name().as_ref())?;
            }
            Event::End(_) if depth == state.text.depth() => state.text.boundary(),
            Event::End(_) => (),
            Event::Text(_) if raw.contains("]]>") => return Err(invalid("invalid XML text")),
            Event::Text(ref text) => state
                .text
                .append(depth, &text.xml10_content().map_err(invalid)?)?,
            Event::GeneralRef(ref entity) => {
                let mut bytes = [0; 4];
                let value = match entity.resolve_char_ref().map_err(invalid)? {
                    Some(ch) if valid_char(ch) => ch.encode_utf8(&mut bytes),
                    Some(_) => return Err(invalid("invalid character reference")),
                    None => resolve_xml_entity(raw).ok_or_else(|| invalid("unknown XML entity"))?,
                };
                state.text.append(depth, value)?;
                if depth == state.text.depth() {
                    state.text.explicit = true;
                }
            }
            Event::CData(ref text) => {
                state.text.boundary();
                state
                    .text
                    .append(depth, &text.xml10_content().map_err(invalid)?)?;
                if depth == state.text.depth() {
                    state.text.complete = true;
                }
            }
            Event::Decl(ref decl) if start == 0 => {
                decl.xml_version().map_err(invalid)?;
            }
            Event::Comment(_) | Event::PI(_) => state.text.boundary(),
            Event::Eof if depth == 0 && state.seen_list => {
                #[cfg(feature = "metadata-bench")]
                crate::acquisition_stats::scan(reader.buffer_position());
                return Ok(None);
            }
            Event::Eof => return Err(invalid("incomplete gamelist")),
            Event::DocType(_) | Event::Decl(_) => {
                return Err(invalid("unexpected XML declaration or DTD"));
            }
            Event::Empty(_) => unreachable!("empty elements expanded by reader"),
        }
        let item = visit(
            state.folder,
            state.depth,
            &event,
            start..reader.buffer_position(),
            &state.text.value,
        )?;
        if matches!(event, Event::End(_)) {
            state.end();
        }
        if item.is_some() {
            return Ok(item);
        }
    };
    let mut done = false;
    std::iter::from_fn(move || {
        if done {
            return None;
        }
        let item = next();
        done = !matches!(item, Ok(Some(_)));
        item.transpose()
    })
}
