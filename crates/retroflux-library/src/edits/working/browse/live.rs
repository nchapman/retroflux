//! Retain a live order across automatic fills. Only a contiguous run of
//! known card edits is safe: a scan, activity edit or missed delta forces a
//! fresh query. Ordinary AllGamesView callers still get strict revision checks.
use super::*;
use std::collections::VecDeque;

// Bound lag independently of the lifetime of the browser or the library.
// A reader beyond either limit falls back to identity-based reconciliation.
const MAX_REVISIONS: usize = 1024;
const MAX_MOVES: usize = 4096;

// Physical entry ID and, only for moves, its old key.
pub(super) type CardChanges = Vec<(i64, Option<Vec<u8>>)>;

#[derive(Default)]
pub(in crate::edits::working) struct Descriptions {
    revisions: VecDeque<(i64, Arc<CardChanges>)>,
    keys: usize,
}

impl Store {
    pub(in crate::edits::working) fn commit_descriptions(
        &self,
        tx: rusqlite::Transaction<'_>,
        moved: CardChanges,
    ) -> Result<()> {
        let revision = tx
            .query_row(
                "SELECT revision FROM browse_state WHERE policy IS NOT NULL",
                [],
                |r| r.get(0),
            )
            .optional()?;
        let Some(revision) = revision else {
            return Ok(tx.commit()?);
        };
        // Readers sampling the new revision must also see the corresponding
        // delta. Don't hold this lock across XML or reader work.
        let mut log = self.descriptions.lock().unwrap();
        tx.commit()?;
        log.keys += moved.len();
        log.revisions.push_back((revision, Arc::new(moved)));
        while log.revisions.len() > MAX_REVISIONS || log.keys > MAX_MOVES {
            log.keys -= log.revisions.pop_front().unwrap().1.len();
        }
        Ok(())
    }
}

impl AllGamesView {
    /// Advance card data without changing the order or membership of this
    /// window. Track the original order separately: [`Self::revision`] will
    /// describe the new cards, not the pinned offsets. Returns `WouldBlock`
    /// for changed search membership or unaccounted revisions.
    pub fn refresh_descriptions(&mut self) -> io::Result<()> {
        self.advance_cards().map_err(as_io)
    }

    fn advance_cards(&mut self) -> Result<()> {
        let store = self.catalog.browse_store()?;
        if store.session.owner.generation.load(Ordering::Acquire) != self.epoch {
            return Err(stale().into());
        }
        let tx = self.db.unchecked_transaction()?;
        let current: i64 = tx.query_row("SELECT revision FROM browse_state", [], |r| r.get(0))?;
        if current == self.revision {
            return Ok(());
        }
        let mut moves = Vec::new();
        let mut revision = self.revision;
        {
            let log = store.descriptions.lock().unwrap();
            for (next, old) in &log.revisions {
                if *next > current || *next <= revision {
                    continue;
                }
                if *next != revision + 1 {
                    return Err(stale().into());
                }
                revision = *next;
                if (self.derived_len.is_none() || self.search.is_some()) && !old.is_empty() {
                    moves.push(old.clone());
                }
            }
        }
        if revision != current {
            return Err(stale().into());
        }
        // A shared Catalog can be enriched without a service notification.
        // Validate in the same read snapshot as the revision before admitting
        // new cards into the frozen ranks, including previously absent matches.
        if let (Some((_, term)), Some(table)) = (&self.search, self.search_table()) {
            let mut statement = tx.prepare_cached(&format!(
                "SELECT EXISTS(SELECT 1 FROM temp.browse_order WHERE entry_id=?1),m.title,e.path
                 FROM {table} b JOIN entries e USING(entry_id)
                 LEFT JOIN metadata m USING(entry_id) WHERE b.entry_id=?1"
            ))?;
            for (id, _) in moves.iter().flat_map(|batch| batch.iter()) {
                let mut rows = statement.query([id])?;
                if let Some(row) = rows.next()?
                    && row.get::<_, bool>(0)? != query::matches_title(row, term)?
                {
                    return Err(stale().into());
                }
            }
        }
        // Derived queries already have private ranks. For the sparse default
        // order overlay just the moved keys, keeping the original block anchors.
        let freeze = self.derived_len.is_none()
            && moves
                .iter()
                .any(|batch| batch.iter().any(|(_, key)| key.is_some()));
        if freeze {
            tx.execute_batch(
                "CREATE TEMP TABLE IF NOT EXISTS original_keys(
                entry_id INTEGER PRIMARY KEY, sort_key BLOB UNIQUE NOT NULL);
                CREATE TEMP VIEW IF NOT EXISTS browse_order AS
                SELECT sort_key,entry_id FROM main.browse_order b
                WHERE NOT EXISTS (SELECT 1 FROM original_keys k WHERE k.entry_id=b.entry_id)
                UNION ALL SELECT sort_key,entry_id FROM original_keys;",
            )?;
            let mut insert =
                tx.prepare_cached("INSERT OR IGNORE INTO original_keys VALUES(?,?)")?;
            for batch in &moves {
                for (id, key) in batch.iter() {
                    if let Some(key) = key {
                        insert.execute(params![id, key])?;
                    }
                }
            }
            // Bound the reader's cumulative overlay, not just the shared log.
            if tx.query_row("SELECT count(*) FROM original_keys", [], |row| {
                row.get::<_, i64>(0)
            })? > MAX_MOVES as i64
            {
                return Err(stale().into());
            }
        }
        tx.commit()?;
        self.frozen |= freeze;
        self.revision = current;
        self.observed_writes = None;
        self.cards.clear();
        self.start = 0;
        Ok(())
    }
}
