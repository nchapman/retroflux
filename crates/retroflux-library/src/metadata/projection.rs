//! The working catalog stores logical ES-DE overrides, not XML markup. Keep
//! membership in the accepted document independent of inventory and edits.

use super::stream::{Record, invalid};
use super::*;
use quick_xml::events::Event;
use rusqlite::{Connection, OptionalExtension, Row};
use std::borrow::Cow;
use std::sync::LazyLock;

// SQLite compares paths byte for byte. Use the journal's slash separator,
// preserving case and literal backslashes in Unix filenames.
pub(crate) fn path_key(path: &Path) -> Option<Cow<'_, str>> {
    let text = path.to_str()?;
    if cfg!(windows) && text.contains('\\') {
        return Some(Cow::Owned(text.replace('\\', "/")));
    }
    Some(Cow::Borrowed(text))
}

pub(crate) fn parse(
    input: impl io::BufRead,
    root: &Path,
) -> io::Result<(Gamelist, Option<String>, Option<String>)> {
    let mut label = None;
    let mut screen = None;
    let mut in_list = false;
    let mut sibling = false;
    let mut child = false;
    let mut label_depth = None;
    let records = stream::records_with(
        input,
        root,
        |_, _| true,
        |depth, event, text| {
            // GamelistFileParser.cpp (ES-DE 0b2897d) picks the first sibling
            // container, even when it follows the list or has no label at all.
            match event {
                Event::Start(start) => match (depth, start.name().as_ref()) {
                    (1, b"gameList") => in_list = true,
                    (1, b"alternativeEmulator") if !sibling => {
                        sibling = true;
                        label = None;
                        label_depth = Some(2);
                    }
                    (2, b"alternativeEmulator") if in_list && !sibling && !child => {
                        child = true;
                        label_depth = Some(3);
                    }
                    _ => (),
                },
                Event::End(end) => {
                    if label_depth == Some(depth) && end.as_ref() == b"label" && label.is_none() {
                        label = Some(text.to_owned());
                    }
                    if label_depth == Some(depth + 1) {
                        label_depth = None;
                    }
                    if depth == 2
                        && in_list
                        && end.as_ref() == b"launchOnOtherScreen"
                        && screen.is_none()
                    {
                        screen = Some(text.to_owned());
                    }
                    if depth == 1 {
                        in_list = false;
                    }
                }
                _ => (),
            }
        },
    );
    let list = Gamelist::from_records(records)?;
    Ok((list, label, screen))
}

fn checked_index(name: &str, folder: bool) -> io::Result<usize> {
    field_index(name, folder).ok_or_else(|| invalid("invalid metadata field for entry kind"))
}

pub(crate) fn field_name(name: &str, folder: bool) -> io::Result<&'static str> {
    Ok(FIELDS[checked_index(name, folder)?].0)
}

pub(crate) fn with_fields(base: &Metadata, fields: &[(&str, String)]) -> io::Result<Metadata> {
    let mut record = Record::default();
    for (name, value) in fields {
        let index = checked_index(name, base.folder)?;
        if !record.insert(index, value) {
            return Err(invalid("duplicate metadata field"));
        }
    }
    // First insert wins, including resets to default.
    for i in 0..FIELDS.len() {
        record.insert(i, base.value(i));
    }
    Ok(record.metadata(base.folder))
}

#[derive(Clone, Copy)]
enum Codec {
    Text,
    Flag,
    Rating,
    Counter,
}
use Codec::*;

// ES-DE MetaData.cpp (6cfa6f8) names belong here, not in the SQL schema.
// Resolve packed record indices once; read and bind in the same column order.
static METADATA: LazyLock<Table> = LazyLock::new(|| {
    Table::new(
        "metadata",
        &[
            ("name", "title", Text),
            ("sortname", "sort_title", Text),
            ("collectionsortname", "collection_sort_title", Text),
            ("desc", "description", Text),
            ("rating", "rating", Rating),
            ("releasedate", "release_date", Text),
            ("developer", "developer", Text),
            ("publisher", "publisher", Text),
            ("genre", "genre", Text),
            ("players", "players", Text),
            ("completed", "completed", Flag),
            ("kidgame", "kid_game", Flag),
            ("hidden", "hidden", Flag),
            ("broken", "broken", Flag),
            ("nogamecount", "exclude_from_counts", Flag),
            ("nomultiscrape", "skip_scrape", Flag),
            ("hidemetadata", "hide_metadata", Flag),
            ("controller", "controller", Text),
            ("altemulator", "emulator", Text),
            ("screen", "screen", Text),
            ("folderlink", "folder_link", Text),
        ],
    )
});
static ACTIVITY: LazyLock<Table> = LazyLock::new(|| {
    Table::new(
        "activity",
        &[
            ("favorite", "favorite", Flag),
            ("playcount", "plays", Counter),
            ("playtime", "seconds", Counter),
            ("lastplayed", "last_played", Text),
        ],
    )
});

struct Table {
    fields: Vec<(usize, Codec)>,
    columns: String,
    upsert: String,
    delete: String,
}

impl Table {
    fn new(table: &str, mapping: &[(&str, &str, Codec)]) -> Self {
        let fields = mapping
            .iter()
            .map(|&(name, _, codec)| {
                let index = FIELDS.iter().position(|f| f.0 == name).unwrap();
                (index, codec)
            })
            .collect();
        let names = mapping.iter().map(|&(_, column, _)| column);
        let columns = names.clone().collect::<Vec<_>>().join(",");
        let update = names
            .map(|c| format!("{c}=excluded.{c}"))
            .collect::<Vec<_>>()
            .join(",");
        let values = vec!["?"; mapping.len()].join(",");
        Self {
            fields,
            upsert: format!(
                "INSERT INTO {table}(entry_id,{columns}) VALUES(?,{values})
                ON CONFLICT(entry_id) DO UPDATE SET {update}"
            ),
            delete: format!("DELETE FROM {table} WHERE entry_id=?"),
            columns,
        }
    }

    fn write(
        &self,
        db: &Connection,
        id: i64,
        metadata: &Metadata,
        cleared: bool,
    ) -> rusqlite::Result<()> {
        if cleared
            && self
                .fields
                .iter()
                .all(|&(i, _)| metadata.value(i) == FIELDS[i].1)
        {
            return Ok(());
        }
        let mut stmt = db.prepare_cached(&self.upsert)?;
        stmt.raw_bind_parameter(1, id)?;
        let mut populated = false;
        for (offset, &(index, codec)) in self.fields.iter().enumerate() {
            let (name, default, _) = FIELDS[index];
            let value = metadata.value(index);
            let param = offset + 2;
            if value == default {
                stmt.raw_bind_parameter(param, rusqlite::types::Null)?;
                continue;
            }
            let canonical = match codec {
                Text => {
                    stmt.raw_bind_parameter(param, value)?;
                    true
                }
                Flag => {
                    stmt.raw_bind_parameter(param, value == "true")?;
                    value == "true"
                }
                Rating => {
                    // SQLite may store negative zero as positive zero.
                    let rating = metadata.rating().abs();
                    stmt.raw_bind_parameter(param, rating)?;
                    value == rating.to_string()
                }
                Counter => {
                    let count = value.parse::<u64>().ok();
                    stmt.raw_bind_parameter(param, count.map(u64::to_be_bytes))?;
                    count.is_some_and(|n| value == n.to_string())
                }
            };
            populated = true;
            if !canonical {
                db.prepare_cached("INSERT INTO spellings(entry_id,field,literal) VALUES(?,?,?)")?
                    .execute((id, name, value))?;
            }
        }
        if populated {
            stmt.raw_execute()?;
        } else if !cleared {
            db.prepare_cached(&self.delete)?.execute([id])?;
        }
        Ok(())
    }
}

fn kind(folder: bool) -> &'static str {
    if folder { "folder" } else { "game" }
}

/// Inside the caller's transaction, reset even unpublished overrides. The
/// caller replays the remaining journal against this newly accepted base.
pub(crate) fn replace(db: &Connection, system: &str, list: &Gamelist) -> rusqlite::Result<()> {
    for table in ["spellings", "metadata", "activity"] {
        db.execute(
            &format!(
                "DELETE FROM {table} WHERE entry_id IN
            (SELECT entry_id FROM entries WHERE system=?)"
            ),
            [system],
        )?;
    }
    db.execute(
        "UPDATE entries SET in_xml=0 WHERE system=? AND in_xml=1",
        [system],
    )?;
    // Keep adjacent paths on nearby pages even when the input is a hash
    // table much larger than the database page cache. Sort references only.
    let mut ordered: Vec<_> = list.games.iter().chain(&list.folders).collect();
    ordered.sort_unstable_by_key(|(path, _)| path.as_os_str());
    let mut insert = db.prepare_cached(
        "INSERT INTO entries(system,path,kind,in_xml) VALUES(?,?,?,1)
         ON CONFLICT(system,path,kind) DO NOTHING",
    )?;
    let mut existing = db.prepare_cached(
        "UPDATE entries SET in_xml=1 WHERE system=? AND path=? AND kind=? RETURNING entry_id",
    )?;
    for (path, metadata) in ordered {
        let path = path_key(path).ok_or_else(|| rusqlite::Error::InvalidPath(path.clone()))?;
        // No RETURNING spool on the common first-import path.
        let key = [system, path.as_ref(), kind(metadata.folder)];
        let id = if insert.execute(key)? == 1 {
            db.last_insert_rowid()
        } else {
            existing.query_row(key, |r| r.get(0))?
        };
        METADATA.write(db, id, metadata, true)?;
        ACTIVITY.write(db, id, metadata, true)?;
    }
    Ok(())
}

fn entry_id(
    db: &Connection,
    system: &str,
    path: &str,
    folder: bool,
    metadata: &Metadata,
) -> rusqlite::Result<i64> {
    if folder != metadata.folder {
        return Err(rusqlite::Error::ToSqlConversionFailure(
            invalid("metadata does not match entry kind").into(),
        ));
    }
    let key = [system, path, kind(folder)];
    if let Some(id) = db
        .prepare_cached("SELECT entry_id FROM entries WHERE system=? AND path=? AND kind=?")?
        .query_row(key, |r| r.get(0))
        .optional()?
    {
        return Ok(id);
    }
    db.prepare_cached("INSERT INTO entries(system,path,kind) VALUES(?,?,?) RETURNING entry_id")?
        .query_row(key, |r| r.get(0))
}

pub(crate) fn put(
    db: &Connection,
    system: &str,
    path: &str,
    folder: bool,
    metadata: &Metadata,
) -> rusqlite::Result<()> {
    let id = entry_id(db, system, path, folder, metadata)?;
    db.prepare_cached("DELETE FROM spellings WHERE entry_id=?")?
        .execute([id])?;
    METADATA.write(db, id, metadata, false)?;
    ACTIVITY.write(db, id, metadata, false)
}

pub(crate) fn put_activity(
    db: &Connection,
    system: &str,
    path: &str,
    folder: bool,
    metadata: &Metadata,
) -> rusqlite::Result<()> {
    let id = entry_id(db, system, path, folder, metadata)?;
    db.prepare_cached(
        "DELETE FROM spellings WHERE entry_id=? AND field IN ('favorite','playcount','playtime')",
    )?
    .execute([id])?;
    ACTIVITY.write(db, id, metadata, false)
}

fn select(filter: &str) -> String {
    format!(
        "SELECT e.path,e.kind,e.entry_id,
                EXISTS(SELECT 1 FROM spellings s WHERE s.entry_id=e.entry_id),{},{}
         FROM entries e LEFT JOIN metadata USING(entry_id) LEFT JOIN activity USING(entry_id)
         WHERE e.system=? AND {filter}",
        METADATA.columns, ACTIVITY.columns
    )
}

fn decode(
    db: &Connection,
    row: &Row<'_>,
    record: &mut Record,
    folder: bool,
) -> rusqlite::Result<Metadata> {
    record.clear_fields();
    // Record takes the first value for each field. Only exceptional entries
    // need a second query; don't multiply large descriptions by a 1:N join.
    if row.get::<_, bool>(3)? {
        let mut stmt = db.prepare_cached("SELECT field,literal FROM spellings WHERE entry_id=?")?;
        let mut rows = stmt.query([row.get::<_, i64>(2)?])?;
        while let Some(spelling) = rows.next()? {
            let name = spelling.get_ref(0)?.as_str()?;
            let index = checked_index(name, folder).map_err(|e| {
                rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, e.into())
            })?;
            record.insert(index, spelling.get_ref(1)?.as_str()?);
        }
    }
    for (offset, &(index, codec)) in METADATA.fields.iter().chain(&ACTIVITY.fields).enumerate() {
        let column = offset + 4;
        let value = row.get_ref(column)?;
        if value == rusqlite::types::ValueRef::Null {
            continue;
        }
        match codec {
            Text => record.insert(index, value.as_str()?),
            Flag => record.insert(index, if row.get(column)? { "true" } else { "false" }),
            Rating => record.insert(index, &row.get::<_, f32>(column)?.to_string()),
            Counter => record.insert(index, &u64::from_be_bytes(row.get(column)?).to_string()),
        };
    }
    Ok(record.metadata(folder))
}

pub(crate) fn load(db: &Connection, system: &str) -> rusqlite::Result<Gamelist> {
    let mut list = Gamelist::default();
    let mut record = Record::default();
    static LOAD: LazyLock<String> = LazyLock::new(|| {
        select("(in_xml=1 OR metadata.entry_id IS NOT NULL OR activity.entry_id IS NOT NULL)")
    });
    let mut stmt = db.prepare_cached(&LOAD)?;
    let mut rows = stmt.query([system])?;
    while let Some(row) = rows.next()? {
        let path = PathBuf::from(row.get_ref(0)?.as_str()?);
        let folder = row.get_ref(1)?.as_str()? == "folder";
        let entries = if folder {
            &mut list.folders
        } else {
            &mut list.games
        };
        entries.insert(path, decode(db, row, &mut record, folder)?);
    }
    Ok(list)
}

pub(crate) fn get(
    db: &Connection,
    system: &str,
    path: &str,
    folder: bool,
) -> rusqlite::Result<Metadata> {
    static GET: LazyLock<String> = LazyLock::new(|| select("e.path=? AND e.kind=?"));
    let mut stmt = db.prepare_cached(&GET)?;
    let metadata = stmt
        .query_row([system, path, kind(folder)], |row| {
            decode(db, row, &mut Record::default(), folder)
        })
        .optional()?;
    Ok(metadata.unwrap_or_else(|| Metadata::empty(folder)))
}

#[cfg(test)]
mod tests;
