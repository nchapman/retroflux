//! Open under the working catalog lock. Schema, binding, data and version
//! change together; even a late replay error must leave v1 recoverable.
use super::*;

#[cfg(test)]
mod tests;

pub(super) const BROWSE: &str = include_str!("../../../../../schemas/es-de/browse.sql");
const SCHEMA: &str = include_str!("../../../../../schemas/es-de/catalog.sql");

pub(super) fn open(db: &mut Connection, fresh: bool, roots: &[Vec<u8>; 3]) -> Result<()> {
    let tx = db.transaction()?;
    let version: i64 = tx.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if fresh && version == 0 {
        tx.execute_batch(SCHEMA)?;
        tx.execute(
            "INSERT INTO binding(id,roms,data,state) VALUES(1,?,?,?)",
            params![roots[0], roots[1], roots[2]],
        )?;
    } else {
        let check = match version {
            1 => "SELECT roms IS ? AND data IS ? AND state IS ? FROM binding",
            2 | 3 => "SELECT id=1 AND roms IS ? AND data IS ? AND state IS ? FROM binding",
            _ => return Err(invalid("unsupported working catalog version").into()),
        };
        // Do not filter the rows: even one matching row plus another is invalid.
        match tx.query_one(check, params![roots[0], roots[1], roots[2]], |r| {
            r.get::<_, bool>(0)
        }) {
            Ok(true) => (),
            Ok(false)
            | Err(
                rusqlite::Error::QueryReturnedNoRows | rusqlite::Error::QueryReturnedMoreThanOneRow,
            ) => {
                return Err(
                    invalid("missing, ambiguous or mismatched working catalog binding").into(),
                );
            }
            Err(error) => return Err(error.into()),
        }
        if version == 1 {
            upgrade(&tx)?;
        }
    }
    if version < 3 {
        tx.execute_batch(BROWSE)?;
        tx.pragma_update(None, "user_version", 3)?;
    }
    tx.commit()?;
    Ok(())
}

fn upgrade(db: &Connection) -> Result<()> {
    if db
        .prepare(
            "SELECT 1 FROM systems WHERE prepared_through IS NOT NULL OR prepared_hash IS NOT NULL",
        )?
        .exists([])?
    {
        return Err(invalid(
            "prepared output in v1 working catalog; reopen with the v1 writer and finish \
             recovery and publication before upgrading",
        )
        .into());
    }
    // Check ownership before joining on the old keys: an orphan must not
    // silently disappear from the journal or artwork queue.
    let invalid_work = "SELECT 1 FROM edits e JOIN systems s USING(system)
        WHERE e.before_value IS NULL OR e.revision<=published_through
           OR e.revision>s.revision OR xml_state='unread'
        UNION ALL SELECT 1 FROM pending_art a JOIN systems s USING(system)
        WHERE fill_revision>revision OR (fill_revision>published_through AND NOT EXISTS (
            SELECT 1 FROM edits e WHERE e.system=a.system AND e.revision=a.fill_revision
                AND e.path=a.path AND e.kind=a.kind AND e.operation='fill'))";
    if db.prepare("PRAGMA foreign_key_check")?.exists([])? || db.prepare(invalid_work)?.exists([])?
    {
        return Err(invalid("invalid v1 working catalog references or journal state").into());
    }
    db.execute_batch(
        "ALTER TABLE binding RENAME TO old_binding;
         ALTER TABLE systems RENAME TO old_systems;
         ALTER TABLE entries RENAME TO old_entries;
         ALTER TABLE edits RENAME TO old_edits;
         ALTER TABLE pending_art RENAME TO old_art;
         DROP INDEX physical_path;
         DROP INDEX favorites;
         DROP INDEX recent;",
    )?;
    db.execute_batch(SCHEMA)?;
    db.execute_batch(
        "INSERT INTO binding(id,roms,data,state) SELECT 1,roms,data,state FROM old_binding;
         INSERT INTO systems(system,xml_state,xml_hash,xml_size,xml_mtime_ns,
            alternative_emulator_label,launch_on_other_screen,generation,revision,published_through)
         SELECT system,xml_state,xml_hash,xml_size,xml_mtime_ns,
            alternative_emulator_label,launch_on_other_screen,generation,revision,published_through
         FROM old_systems;
         INSERT INTO entries(system,path,kind,present,in_xml)
         SELECT system,path,kind,present,in_xml FROM old_entries;",
    )?;
    project(db)?;
    db.execute_batch(
        "INSERT INTO edits(system,revision,entry_id,field,operation,before_value,value)
         SELECT system,revision,entry_id,field,operation,before_value,value
         FROM old_edits JOIN entries USING(system,path,kind);
         INSERT INTO pending_art(entry_id,fill_revision,description_hash,remote)
         SELECT entry_id,fill_revision,description_hash,remote
         FROM old_art JOIN entries USING(system,path,kind);
         DROP TABLE old_art;
         DROP TABLE old_edits;
         DROP TABLE old_entries;
         DROP TABLE old_systems;
         DROP TABLE old_binding;",
    )?;
    let mut systems =
        db.prepare("SELECT system,revision FROM systems WHERE revision>published_through")?;
    let mut rows = systems.query([])?;
    while let Some(row) = rows.next()? {
        journal::reduce(db, row.get_ref(0)?.as_str()?, row.get(1)?)?;
    }
    Ok(())
}

fn project(db: &Connection) -> Result<()> {
    // These names belong to v1, independent of the current adapter's field order.
    let mut read = db.prepare(
        "SELECT system,path,kind,name,sortname,collectionsortname,\"desc\",rating,releasedate,
         developer,publisher,genre,players,favorite,completed,kidgame,hidden,broken,nogamecount,
         nomultiscrape,hidemetadata,playcount,playtime,screen,controller,altemulator,folderlink,lastplayed
         FROM old_entries",
    )?;
    let mut rows = read.query([])?;
    while let Some(row) = rows.next()? {
        let mut fields = Vec::new();
        for i in 3..row.as_ref().column_count() {
            if let Some(value) = row.get::<_, Option<String>>(i)? {
                fields.push((row.as_ref().column_name(i)?, value));
            }
        }
        if !fields.is_empty() {
            let folder = row.get_ref(2)?.as_str()? == "folder";
            let metadata = projection::with_fields(&Metadata::empty(folder), &fields)?;
            projection::put(
                db,
                row.get_ref(0)?.as_str()?,
                row.get_ref(1)?.as_str()?,
                folder,
                &metadata,
            )?;
        }
    }
    Ok(())
}
