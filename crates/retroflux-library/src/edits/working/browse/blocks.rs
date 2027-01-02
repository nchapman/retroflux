//! Sparse ranks for one ordered view. Persist keys and sizes, not ranks: inserting
//! near the front must not dirty every later rank. Load and use the in-memory
//! ranks against the same snapshot of browse_order.
use rusqlite::{Connection, OptionalExtension, Result};

const TARGET: usize = 128;
const MAX: usize = 2 * TARGET;
const MIN: usize = TARGET / 2;

pub(super) struct Blocks {
    starts: Vec<(Vec<u8>, usize)>,
    len: usize,
}

impl Blocks {
    pub(super) fn load(db: &Connection) -> Result<Self> {
        let mut query =
            db.prepare_cached("SELECT start_key,size FROM browse_blocks ORDER BY start_key")?;
        let mut rows = query.query([])?;
        let mut starts = Vec::new();
        let mut len = 0;
        while let Some(row) = rows.next()? {
            starts.push((row.get(0)?, len));
            len += row.get::<_, u16>(1)? as usize;
        }
        Ok(Self { starts, len })
    }

    pub(super) fn len(&self) -> usize {
        self.len
    }

    pub(super) fn seek(&self, position: usize) -> Option<(&[u8], usize)> {
        if position >= self.len {
            return None;
        }
        let end = self.starts.partition_point(|(_, rank)| *rank <= position);
        let (start, rank) = &self.starts[end - 1];
        Some((start, position - rank))
    }

    pub(super) fn position(&self, db: &Connection, key: &[u8]) -> Result<Option<usize>> {
        let end = self
            .starts
            .partition_point(|(start, _)| start.as_slice() <= key);
        let Some((start, rank)) = self.starts[..end].last() else {
            return Ok(None);
        };
        db.prepare_cached(
            "SELECT (SELECT count(*) FROM browse_order WHERE sort_key>=?1 AND sort_key<?2)
             FROM browse_order WHERE sort_key=?2",
        )?
        .query_row([start.as_slice(), key], |row| {
            Ok(rank + row.get::<_, u16>(0)? as usize)
        })
        .optional()
    }
}

/// Called after all order edits, with both sides of each move. Visit old
/// intervals left to right so a split never changes a later interval's bounds.
pub(super) fn maintain(db: &Connection, changed: &[Vec<u8>]) -> Result<()> {
    if changed.is_empty() {
        return Ok(());
    }
    if !db.query_row("SELECT EXISTS(SELECT 1 FROM browse_blocks)", [], |row| {
        row.get::<_, bool>(0)
    })? {
        // Initial import: stream the ordered index once, without sorting the batch.
        rebuild(db, &[])?;
        return Ok(());
    }
    let mut keys: Vec<_> = changed.iter().map(Vec::as_slice).collect();
    keys.sort_unstable();
    let mut pending = keys.as_slice();
    let mut floor = db.prepare_cached(
        "SELECT start_key FROM browse_blocks WHERE start_key<=? ORDER BY start_key DESC LIMIT 1",
    )?;
    while let Some(&key) = pending.first() {
        // The empty BLOB also covers insertions before the first anchor.
        let start: Vec<u8> = floor
            .query_row([key], |row| row.get(0))
            .optional()?
            .unwrap_or_default();
        let Some(end) = rebuild(db, &start)? else {
            break;
        };
        pending = &pending[pending.partition_point(|&key| key < end.as_slice())..];
    }
    Ok(())
}

/// Return the first untouched anchor. A nonempty short block absorbs its
/// right neighbor (possibly also changed); only the last may stay under MIN.
fn rebuild(db: &Connection, start: &[u8]) -> Result<Option<Vec<u8>>> {
    let mut next = db.prepare_cached(
        "SELECT start_key FROM browse_blocks WHERE start_key>? ORDER BY start_key LIMIT 1",
    )?;
    let mut delete = db.prepare_cached("DELETE FROM browse_blocks WHERE start_key=?")?;
    let mut order =
        db.prepare_cached("SELECT sort_key FROM browse_order WHERE sort_key>=? ORDER BY sort_key")?;
    let mut rows = order.query([start])?;
    let mut row = rows.next()?;
    let mut anchors = Vec::new();
    let mut size = 0usize;
    let mut lower = start.to_vec();
    let end = loop {
        delete.execute([&lower])?;
        let upper: Option<Vec<u8>> = next.query_row([&lower], |r| r.get(0)).optional()?;
        while let Some(current) = row {
            let key = current.get_ref(0)?.as_blob()?;
            if upper.as_deref().is_some_and(|end| key >= end) {
                break;
            }
            if size.is_multiple_of(TARGET) {
                anchors.push(key.to_vec());
            }
            size += 1;
            row = rows.next()?;
        }
        match upper {
            Some(key) if (1..MIN).contains(&size) => lower = key,
            _ => break upper,
        }
    };

    // Leave headroom for edits, but don't split a block until it exceeds MAX.
    let mut insert = db.prepare_cached("INSERT INTO browse_blocks(start_key,size) VALUES(?,?)")?;
    for key in anchors {
        let count = if size > MAX { TARGET } else { size };
        insert.execute((key, count as i64))?;
        size -= count;
        if size == 0 {
            break;
        }
    }
    Ok(end)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn database() -> Result<Connection> {
        let db = Connection::open_in_memory()?;
        db.execute_batch(
            "CREATE TABLE browse_order(sort_key BLOB PRIMARY KEY,entry_id INTEGER NOT NULL UNIQUE) STRICT, WITHOUT ROWID;
             CREATE TABLE browse_blocks(start_key BLOB PRIMARY KEY,size INTEGER NOT NULL CHECK(size>0)) STRICT, WITHOUT ROWID;",
        )?;
        Ok(db)
    }

    fn insert(db: &Connection, ids: impl Iterator<Item = u32>) -> Result<Vec<Vec<u8>>> {
        let mut statement = db.prepare("INSERT INTO browse_order VALUES(?,?)")?;
        ids.map(|id| {
            let key = id.to_be_bytes().to_vec();
            statement.execute((&key, id))?;
            Ok(key)
        })
        .collect()
    }

    fn check(db: &Connection) -> Result<()> {
        let blocks = Blocks::load(db)?;
        let keys = db
            .prepare("SELECT sort_key FROM browse_order ORDER BY sort_key")?
            .query_map([], |row| row.get::<_, Vec<u8>>(0))?
            .collect::<Result<Vec<_>>>()?;
        assert_eq!(blocks.len(), keys.len());
        assert_eq!(blocks.seek(keys.len()), None);
        assert_eq!(blocks.position(db, &[0xff; 8])?, None);
        for window in blocks.starts.windows(2) {
            assert!(window[1].1 - window[0].1 >= MIN);
        }
        for (rank, key) in keys.iter().enumerate() {
            let (start, offset) = blocks.seek(rank).unwrap();
            assert!(offset < MAX);
            assert_eq!(keys[rank - offset], start);
            assert_eq!(blocks.position(db, key)?, Some(rank));
        }
        Ok(())
    }

    #[test]
    fn local_edits_split_without_rewriting_later_ranks() -> Result<()> {
        let db = database()?;
        check(&db)?;
        maintain(&db, &insert(&db, (1..=4096).rev())?)?;
        for id in (4097..=4353).chain([0]) {
            let keys = insert(&db, std::iter::once(id))?;
            let before = db.total_changes();
            maintain(&db, &keys)?;
            assert!(db.total_changes() - before <= 3);
        }
        check(&db)?;
        let blocks = Blocks::load(&db)?;
        assert_eq!(blocks.position(&db, &[])?, None);
        assert_eq!(blocks.position(&db, &[0, 0, 0, 1, 0])?, None);

        // Shrink the first block below MIN, forcing a merge with its neighbor.
        db.execute("DELETE FROM browse_order WHERE entry_id<80", [])?;
        let removed: Vec<_> = (0u32..80).map(|id| id.to_be_bytes().to_vec()).collect();
        let before = db.total_changes();
        maintain(&db, &removed)?;
        assert!(db.total_changes() - before <= 4);
        check(&db)
    }

    #[test]
    fn compacts_after_deleting_all_but_one_row_per_block() -> Result<()> {
        let db = database()?;
        let keys = insert(&db, 0..8192)?;
        maintain(&db, &keys)?;
        db.execute("DELETE FROM browse_order WHERE entry_id % 128 != 1", [])?;
        let (kept, removed): (Vec<_>, Vec<_>) = keys.into_iter().partition(|key| key[3] % 128 == 1);
        maintain(&db, &removed)?;
        check(&db)?;
        assert_eq!(Blocks::load(&db)?.starts.len(), 1);
        db.execute("DELETE FROM browse_order", [])?;
        maintain(&db, &kept)?;
        check(&db)
    }

    #[test]
    fn mixed_batches_move_and_remove_keys_across_old_boundaries() -> Result<()> {
        let db = database()?;
        maintain(&db, &insert(&db, 0..1024)?)?;
        let mut state = 17u32;
        let mut random = || {
            state = state.wrapping_mul(1664525).wrapping_add(1013904223);
            state
        };
        for _ in 0..32 {
            let tx = db.unchecked_transaction()?;
            let mut changed = Vec::new();
            for _ in 0..(1 + random() % 100) {
                let id = random() >> 22;
                if let Some(old) = tx
                    .prepare_cached("DELETE FROM browse_order WHERE entry_id=? RETURNING sort_key")?
                    .query_row([id], |row| row.get(0))
                    .optional()?
                {
                    changed.push(old);
                }
                if random() >> 30 != 0 {
                    let mut key = random().to_be_bytes().to_vec();
                    key.extend(id.to_be_bytes());
                    tx.execute("INSERT INTO browse_order VALUES(?,?)", (&key, id))?;
                    changed.push(key);
                }
            }
            maintain(&tx, &changed)?;
            tx.commit()?;
            check(&db)?;
        }
        Ok(())
    }
}
