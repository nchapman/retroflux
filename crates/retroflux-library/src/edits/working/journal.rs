//! Unpublished changes. All writes belong to the caller's transaction.
use super::*;

pub(super) struct Patch {
    pub path: PathBuf,
    pub folder: bool,
    pub fields: Vec<(&'static str, String)>,
}

fn check_path(text: &str) -> Result<()> {
    if !crate::visible(Path::new(text))
        || text.contains([':', '\\'])
        || text.chars().any(char::is_control)
        || text.split('/').any(|s| s.is_empty() || s == ".")
    {
        return Err("invalid journal path".into());
    }
    Ok(())
}

fn timestamp(value: &str) -> bool {
    value.len() == 15
        && value.as_bytes()[8] == b'T'
        && value
            .bytes()
            .enumerate()
            .all(|(i, b)| i == 8 || b.is_ascii_digit())
        && chrono::NaiveDateTime::parse_from_str(value, crate::edits::TIMESTAMP).is_ok()
}

fn add(before: &str, delta: &str) -> Result<String> {
    if !delta.bytes().all(|b| b.is_ascii_digit()) || !before.bytes().all(|b| b.is_ascii_digit()) {
        return Err("invalid decimal counter or delta".into());
    }
    let delta = delta.parse::<u64>()?;
    if delta == 0 {
        return Err("empty counter increment".into());
    }
    Ok(before
        .parse::<u64>()?
        .checked_add(delta)
        .ok_or_else(|| invalid("counter overflow"))?
        .to_string())
}

// Match the XML writer's token and character limits before committing a fill.
fn valid_text(value: &str) -> bool {
    value.len() < 1024 * 1024
        && value.chars().all(|c| matches!(c, '\t' | '\n' | '\r' | ' '..='\u{d7ff}' | '\u{e000}'..='\u{fffd}' | '\u{10000}'..))
}

// Keep imported spellings in the projection, but journal set operations
// against their logical values. Counters still require a valid operand.
fn before_value<'a>(field: &str, literal: &'a str) -> &'a str {
    match field {
        "favorite" if literal != "true" => "false",
        "lastplayed" if !timestamp(literal) => "0",
        _ => literal,
    }
}

// The schema restricts the vocabulary, but a recovered journal must also
// contain values we could actually have authored.
fn apply(folder: bool, field: &str, op: &str, before: &str, value: &str) -> Result<String> {
    if !valid_text(value) {
        return Err(invalid("invalid journal text").into());
    }
    let valid = match (folder, op, field) {
        (false, "add", "playcount" | "playtime") => return add(before, value),
        (false, "set", "favorite") => {
            matches!(value, "true" | "false") && matches!(before, "true" | "false")
        }
        (_, "set", "lastplayed") => timestamp(value) && (before == "0" || timestamp(before)),
        (false, "fill", "rating") => (0.0..=1.0).contains(&value.parse::<f32>()?),
        (false, "fill", "releasedate") => timestamp(value) && value.ends_with("T000000"),
        (false, "fill", "name" | "desc" | "developer" | "publisher" | "genre" | "players") => {
            !value.trim().is_empty()
        }
        _ => false,
    };
    if !valid {
        return Err(format!("invalid journal {op} for {field}").into());
    }
    Ok(value.to_owned())
}

pub(super) fn entry_id(db: &Connection, system: &str, path: &str, folder: bool) -> Result<i64> {
    let kind = if folder { "folder" } else { "game" };
    Ok(db
        .prepare_cached("SELECT entry_id FROM entries WHERE system=? AND path=? AND kind=?")?
        .query_row([system, path, kind], |row| row.get(0))?)
}

pub(super) fn is_activity(name: &str) -> bool {
    matches!(name, "favorite" | "playcount" | "playtime" | "lastplayed")
}

pub(super) fn apply_fields(
    db: &Connection,
    system: &str,
    path: &str,
    folder: bool,
    base: &Metadata,
    fields: &[(&str, String)],
) -> Result<Metadata> {
    let updated = projection::with_fields(base, fields)?;
    if fields.iter().all(|(name, _)| is_activity(name)) {
        projection::put_activity(db, system, path, folder, &updated)?;
    } else {
        projection::put(db, system, path, folder, &updated)?;
    }
    Ok(updated)
}

pub(super) fn append(
    db: &Connection,
    system: &str,
    revision: i64,
    edit: &Edit<'_>,
    fill: bool,
) -> Result<Metadata> {
    let path: &str = &key(edit.path)?;
    check_path(path)?;
    let folder = edit.folder;
    let base = projection::get(db, system, path, folder)?;
    let op = if fill { "fill" } else { "set" };
    if fill && edit.increment.is_some() {
        return Err("counter increment in a fill".into());
    }
    if (edit.fields.is_empty() && edit.increment.is_none()) || revision <= 0 {
        return Err("invalid journal revision or empty edit".into());
    }
    let delta = edit
        .increment
        .map(|(name, amount)| (name, amount.to_string()));
    let operations = edit
        .fields
        .iter()
        .map(|(name, value)| (*name, op, value.as_str()))
        .chain(
            delta
                .as_ref()
                .map(|(name, value)| (*name, "add", value.as_str())),
        );
    let mut fields = Vec::new();
    let mut journal = Vec::new();
    for (name, op, value) in operations {
        let before = before_value(name, base.get(name).ok_or("invalid journal field")?);
        fields.push((name, apply(folder, name, op, before, value)?));
        journal.push((name, op, before, value));
    }
    let updated = apply_fields(db, system, path, folder, &base, &fields)?;
    let entry_id = entry_id(db, system, path, folder)?;
    let mut insert = db.prepare_cached(
        "INSERT INTO edits(system,revision,entry_id,field,operation,before_value,value)
         VALUES (?,?,?,?,?,?,?)",
    )?;
    for (name, op, before, value) in journal {
        insert.execute(params![system, revision, entry_id, name, op, before, value])?;
    }
    Ok(updated)
}

pub(super) fn reduce(db: &Connection, system: &str, through: i64) -> Result<Vec<Patch>> {
    fold(db, system, through, false)
}

pub(super) fn rebase(db: &Connection, system: &str) -> Result<()> {
    fold(db, system, i64::MAX, true)?;
    Ok(())
}

// Each field is an independent chain. Validate the original chain even when
// replaying against a different XML base. Materialize the input so that fixing
// before-values during replay cannot change what the SQLite cursor sees.
fn fold(db: &Connection, system: &str, through: i64, rebase: bool) -> Result<Vec<Patch>> {
    let mut read = db.prepare(
        "WITH pending AS MATERIALIZED (
            SELECT path,kind,field,revision,operation,before_value,value,entry_id
            FROM edits JOIN entries USING(system,entry_id)
            WHERE system=? AND revision<=?
         ) SELECT * FROM pending ORDER BY path,kind,field,revision",
    )?;
    let mut repair = db.prepare_cached(
        "UPDATE edits SET before_value=?,value=?
         WHERE system=? AND revision=? AND entry_id=? AND field=?",
    )?;
    let mut rows = read.query(params![system, through])?;
    let mut row = rows.next()?;
    let mut patches = Vec::new();
    while let Some(first) = row {
        let entry_id: i64 = first.get(7)?;
        let path: String = first.get(0)?;
        check_path(&path)?;
        let kind: String = first.get(1)?;
        let folder = match kind.as_str() {
            "folder" => true,
            "game" => false,
            _ => return Err("invalid journal kind".into()),
        };
        let fresh = rebase
            .then(|| projection::get(db, system, &path, folder))
            .transpose()?;
        let mut fields = Vec::new();
        while let Some(start) = row {
            if start.get::<_, i64>(7)? != entry_id {
                break;
            }
            let field = projection::field_name(start.get_ref(2)?.as_str()?, folder)?;
            let initial: String = start.get(5)?;
            let external = fresh
                .as_ref()
                .and_then(|m| m.get(field))
                .map(|literal| before_value(field, literal))
                .unwrap_or(&initial);
            let mut original = initial.clone();
            let mut current = external.to_owned();
            while let Some(item) = row {
                if item.get::<_, i64>(7)? != entry_id || item.get_ref(2)?.as_str()? != field {
                    break;
                }
                let revision: i64 = item.get(3)?;
                let op = item.get_ref(4)?.as_str()?;
                let before = item.get_ref(5)?.as_str()?;
                let value = item.get_ref(6)?.as_str()?;
                if revision <= 0 || original != before {
                    return Err(format!("broken journal chain for {path} {field}").into());
                }
                original = apply(folder, field, op, before, value)?;
                if rebase {
                    // Keep deltas, not absolute totals. A winning external
                    // timestamp must also survive the next prefix reduction.
                    let operand = if field == "lastplayed" {
                        current.as_str().max(value)
                    } else {
                        value
                    };
                    let next = apply(folder, field, op, &current, operand)?;
                    if current != before || operand != value {
                        let count = repair.execute(params![
                            current, operand, system, revision, entry_id, field
                        ])?;
                        if count != 1 {
                            return Err("missing journal operation".into());
                        }
                    }
                    current = next;
                }
                row = rows.next()?;
            }
            if field == "favorite" && external != initial && external != original {
                return Err(format!("conflicting favorite for {path}").into());
            }
            fields.push((field, if rebase { current } else { original }));
        }
        if let Some(base) = fresh {
            apply_fields(db, system, &path, folder, &base, &fields)?;
        } else {
            patches.push(Patch {
                path: path.into(),
                folder,
                fields,
            });
        }
    }
    Ok(patches)
}

#[cfg(test)]
mod tests {
    use super::*;

    const EARLY: &str = "20250201T010101";
    const LATE: &str = "20250201T020202";

    fn database() -> Result<Connection> {
        let db = Connection::open_in_memory()?;
        db.execute_batch(include_str!("../../../../../schemas/es-de/catalog.sql"))?;
        db.execute("INSERT INTO systems(system) VALUES ('gb')", [])?;
        Ok(db)
    }

    fn activity(time: &str, counter: &'static str, delta: u64) -> Edit<'static> {
        Edit {
            path: Path::new("A.gb"),
            folder: false,
            fields: vec![("lastplayed", time.to_owned())],
            increment: Some((counter, delta)),
        }
    }

    fn set_base(db: &Connection, fields: &[(&str, String)]) -> Result<()> {
        let base = projection::with_fields(&Metadata::empty(false), fields)?;
        projection::put(db, "gb", "A.gb", false, &base)?;
        Ok(())
    }

    #[test]
    fn prefix_is_independent_of_the_working_row() -> Result<()> {
        let db = database()?;
        set_base(&db, &[("playcount", "007".into())])?;
        append(&db, "gb", 1, &activity(LATE, "playcount", 1), false)?;
        append(&db, "gb", 2, &activity(EARLY, "playtime", 5), false)?;
        append(&db, "gb", 3, &activity(LATE, "playcount", 1), false)?;
        let prefix = reduce(&db, "gb", 2)?;
        assert_eq!(prefix.len(), 1);
        assert_eq!(
            prefix[0].fields,
            [
                ("lastplayed", EARLY.into()),
                ("playcount", "8".into()),
                ("playtime", "5".into())
            ]
        );
        db.execute("DELETE FROM edits WHERE revision<=2", [])?;
        assert!(
            reduce(&db, "gb", 3)?[0]
                .fields
                .contains(&("playcount", "9".into()))
        );
        Ok(())
    }

    #[test]
    fn replay_repairs_the_chain_without_replacing_deltas() -> Result<()> {
        let db = database()?;
        for revision in 1..=2 {
            append(&db, "gb", revision, &activity(EARLY, "playcount", 1), false)?;
        }
        set_base(
            &db,
            &[
                ("playcount", "010".into()),
                ("lastplayed", LATE.into()),
                ("name", "External".into()),
            ],
        )?;
        rebase(&db, "gb")?;
        let game = projection::get(&db, "gb", "A.gb", false)?;
        assert_eq!(game.get("name"), Some("External"));
        assert_eq!(game.get("playcount"), Some("12"));
        assert_eq!(game.get("lastplayed"), Some(LATE));
        for (through, count) in [(1, "11"), (2, "12")] {
            assert_eq!(
                reduce(&db, "gb", through)?[0].fields,
                [("lastplayed", LATE.into()), ("playcount", count.into())]
            );
        }
        db.execute(
            "UPDATE edits SET before_value='10' WHERE revision=2 AND field='playcount'",
            [],
        )?;
        assert!(reduce(&db, "gb", 2).is_err());
        assert!(rebase(&db, "gb").is_err());
        Ok(())
    }

    #[test]
    fn only_valid_timestamps_can_win_a_rebase() -> Result<()> {
        let db = database()?;
        append(&db, "gb", 1, &activity(EARLY, "playcount", 1), false)?;
        set_base(&db, &[("lastplayed", "unknown".into())])?;
        rebase(&db, "gb")?;
        assert_eq!(
            projection::get(&db, "gb", "A.gb", false)?.get("lastplayed"),
            Some(EARLY)
        );
        db.execute(
            "UPDATE edits SET value='unknown' WHERE field='lastplayed'",
            [],
        )?;
        assert!(reduce(&db, "gb", 1).is_err());
        Ok(())
    }

    #[test]
    fn favorite_conflict_compares_first_and_final_choices() -> Result<()> {
        let db = database()?;
        for (revision, choice) in [(1, true), (2, false)] {
            let edit = Edit {
                path: Path::new("A.gb"),
                folder: false,
                fields: vec![("favorite", choice.to_string())],
                increment: None,
            };
            append(&db, "gb", revision, &edit, false)?;
        }
        set_base(&db, &[("favorite", "true".into())])?;
        let tx = db.unchecked_transaction()?;
        assert!(rebase(&tx, "gb").is_err());
        tx.rollback()?;
        db.execute("DELETE FROM edits WHERE revision=2", [])?;
        rebase(&db, "gb")?;
        assert_eq!(
            reduce(&db, "gb", 1)?[0].fields,
            [("favorite", "true".into())]
        );
        Ok(())
    }

    #[test]
    fn fill_and_folder_stay_separate_at_the_same_path() -> Result<()> {
        let db = database()?;
        let mut edit = Edit {
            path: Path::new("A.gb"),
            folder: false,
            fields: vec![("name", "Title".into()), ("desc", "Text".into())],
            increment: None,
        };
        append(&db, "gb", 1, &edit, true)?;
        edit.folder = true;
        edit.fields = vec![("lastplayed", LATE.into())];
        append(&db, "gb", 2, &edit, false)?;
        let patches = reduce(&db, "gb", 2)?;
        assert_eq!(patches.len(), 2);
        assert_eq!(patches[0].path, patches[1].path);
        assert!(patches[0].folder && !patches[1].folder);
        assert_eq!(patches[0].fields, edit.fields);
        assert_eq!(
            patches[1].fields,
            [("desc", "Text".into()), ("name", "Title".into())]
        );
        Ok(())
    }

    #[test]
    fn rejects_invalid_activity_on_input_and_recovery() -> Result<()> {
        let db = database()?;
        assert!(
            append(
                &db,
                "gb",
                1,
                &activity("20250230T000000", "playtime", 1),
                false
            )
            .is_err()
        );
        append(&db, "gb", 1, &activity(EARLY, "playtime", u64::MAX), false)?;
        assert!(append(&db, "gb", 2, &activity(LATE, "playtime", 1), false).is_err());
        for delta in ["0", "-1", "x", "18446744073709551616"] {
            db.execute("UPDATE edits SET value=? WHERE field='playtime'", [delta])?;
            assert!(reduce(&db, "gb", 1).is_err());
        }
        Ok(())
    }
}
