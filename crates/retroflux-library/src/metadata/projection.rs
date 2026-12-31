//! The working catalog stores logical ES-DE overrides, not XML markup. Keep
//! membership in the accepted document independent of inventory and edits.

use super::stream::{Record, invalid};
use super::*;
use quick_xml::events::Event;
use rusqlite::{Connection, OptionalExtension, Row, Statement};
use std::sync::LazyLock;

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

struct Sql {
    clear: String,
    upsert: String,
    load: String,
    get: String,
}

// Generate identifiers only from the static declarations. Bind values in
// declaration order, which need not match the physical order of the columns.
static SQL: LazyLock<Sql> = LazyLock::new(|| {
    let columns = FIELDS.iter().map(|(name, _, _)| format!("\"{name}\""));
    let names = columns.clone().collect::<Vec<_>>().join(",");
    let clear = columns
        .clone()
        .map(|c| format!("{c}=NULL"))
        .collect::<Vec<_>>()
        .join(",");
    let update = columns
        .map(|c| format!("{c}=excluded.{c}"))
        .collect::<Vec<_>>()
        .join(",");
    let values = ["?"; FIELDS.len()].join(",");
    let populated = format!("(in_xml=1 OR coalesce({names}) IS NOT NULL)");
    Sql {
        clear: format!("UPDATE entries SET in_xml=0,{clear} WHERE system=? AND {populated}"),
        upsert: format!("INSERT INTO entries(system,path,kind,in_xml,{names}) VALUES(?,?,?,?,{values})
            ON CONFLICT(system,path,kind) DO UPDATE SET in_xml=max(in_xml,excluded.in_xml),{update}"),
        load: format!("SELECT {names},path,kind FROM entries WHERE system=? AND {populated}"),
        get: format!("SELECT {names} FROM entries WHERE system=? AND path=? AND kind=?"),
    }
});

fn kind(folder: bool) -> &'static str {
    if folder { "folder" } else { "game" }
}

fn upsert(
    stmt: &mut Statement<'_>,
    system: &str,
    path: &str,
    metadata: &Metadata,
    in_xml: bool,
) -> rusqlite::Result<()> {
    stmt.raw_bind_parameter(1, system)?;
    stmt.raw_bind_parameter(2, path)?;
    stmt.raw_bind_parameter(3, kind(metadata.folder))?;
    stmt.raw_bind_parameter(4, in_xml)?;
    for (i, (_, default, _)) in FIELDS.iter().enumerate() {
        let value = metadata.value(i);
        stmt.raw_bind_parameter(5 + i, (value != *default).then_some(value))?;
    }
    stmt.raw_execute()?;
    Ok(())
}

/// Inside the caller's transaction, reset even unpublished overrides. The
/// caller replays the remaining journal against this newly accepted base.
pub(crate) fn replace(db: &Connection, system: &str, list: &Gamelist) -> rusqlite::Result<()> {
    db.prepare_cached(&SQL.clear)?.execute([system])?;
    let mut stmt = db.prepare_cached(&SQL.upsert)?;
    for (path, metadata) in list.games.iter().chain(&list.folders) {
        let path = path
            .to_str()
            .ok_or_else(|| rusqlite::Error::InvalidPath(path.clone()))?;
        upsert(&mut stmt, system, path, metadata, true)?;
    }
    Ok(())
}

pub(crate) fn put(
    db: &Connection,
    system: &str,
    path: &str,
    folder: bool,
    metadata: &Metadata,
) -> rusqlite::Result<()> {
    if folder != metadata.folder {
        return Err(rusqlite::Error::ToSqlConversionFailure(
            invalid("metadata does not match entry kind").into(),
        ));
    }
    let mut stmt = db.prepare_cached(&SQL.upsert)?;
    upsert(&mut stmt, system, path, metadata, false)
}

fn decode(row: &Row<'_>, record: &mut Record, folder: bool) -> rusqlite::Result<Metadata> {
    record.clear_fields();
    for i in 0..FIELDS.len() {
        if let Some(value) = row.get_ref(i)?.as_str_or_null()? {
            record.insert(i, value);
        }
    }
    Ok(record.metadata(folder))
}

pub(crate) fn load(db: &Connection, system: &str) -> rusqlite::Result<Gamelist> {
    let mut list = Gamelist::default();
    let mut record = Record::default();
    let mut stmt = db.prepare_cached(&SQL.load)?;
    let mut rows = stmt.query([system])?;
    while let Some(row) = rows.next()? {
        let path = PathBuf::from(row.get_ref(FIELDS.len())?.as_str()?);
        let folder = row.get_ref(FIELDS.len() + 1)?.as_str()? == "folder";
        let entries = if folder {
            &mut list.folders
        } else {
            &mut list.games
        };
        entries.insert(path, decode(row, &mut record, folder)?);
    }
    Ok(list)
}

pub(crate) fn get(
    db: &Connection,
    system: &str,
    path: &str,
    folder: bool,
) -> rusqlite::Result<Metadata> {
    let mut stmt = db.prepare_cached(&SQL.get)?;
    let metadata = stmt
        .query_row([system, path, kind(folder)], |row| {
            decode(row, &mut Record::default(), folder)
        })
        .optional()?;
    Ok(metadata.unwrap_or_else(|| Metadata::empty(folder)))
}

#[cfg(test)]
mod tests;
