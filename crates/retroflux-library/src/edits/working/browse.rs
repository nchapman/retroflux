//! Worker-only All Games snapshots. A position is meaningful only within one
//! revision. Like RetroArch's staged row checks (menu_displaylist.c, 4e43908),
//! check the source before reuse; equal lengths don't imply equal identities.
use super::*;
use rusqlite::OpenFlags;

mod blocks;
mod index;
mod live;
mod navigation;
pub(super) use live::Descriptions;
mod query;
pub(super) use index::{dirty, retitle};
pub use query::{GameOrder, GameScope};
#[cfg(test)]
mod tests;

/// Lightweight display data. Identity is the system ID and system-relative
/// path, never the row number. A card is not authorization to open a file.
#[derive(Clone, Debug, PartialEq)]
pub struct GameCard {
    pub system: String,
    pub path: PathBuf,
    pub title: String,
    pub favorite: bool,
    pub plays: u64,
    pub rating: f32,
}

/// A bounded card window on one published revision. Holds the working session
/// open, but no transaction or writer lock between requests. Reopen on
/// `WouldBlock` and restore selection by identity, not the previous offset.
pub struct AllGamesView {
    db: Connection,
    catalog: Catalog,
    revision: i64,
    epoch: usize,
    blocks: blocks::Blocks,
    derived_len: Option<usize>,
    search: Option<(GameScope, String)>,
    frozen: bool,
    screen: usize,
    start: usize,
    cards: Vec<GameCard>,
    observed_writes: Option<u64>,
    reads: usize,
    decoded: usize,
}

fn policy(extensions: &[&str]) -> Vec<u8> {
    // Bump the prefix if eligibility, the registry or ordering semantics change.
    let mut key = b"all-games:1".to_vec();
    let mut extensions: Vec<_> = extensions
        .iter()
        .map(|ext| ext.to_ascii_lowercase())
        .collect();
    extensions.sort_unstable();
    extensions.dedup();
    for ext in extensions {
        key.extend((ext.len() as u64).to_be_bytes());
        key.extend(ext.as_bytes());
    }
    key
}

fn stale() -> io::Error {
    io::Error::new(io::ErrorKind::WouldBlock, "All Games revision changed")
}

impl Catalog {
    fn browse_store(&self) -> io::Result<&Arc<Store>> {
        self.persistent().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::Unsupported,
                "virtual lists require a working catalog",
            )
        })
    }

    /// Open the last complete order for this filter, without checking or
    /// reading portable files. `NotFound` means maintenance is required.
    /// Use `index_all_games` separately when the source library changes.
    pub fn all_games_view(&self, extensions: &[&str], screen: usize) -> io::Result<AllGamesView> {
        if !(1..=256).contains(&screen) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let store = self.browse_store()?;
        let epoch = store.session.owner.generation.load(Ordering::Acquire);
        if epoch != store.browse_epoch.load(Ordering::Acquire) {
            return Err(io::ErrorKind::NotFound.into());
        }
        let mut db = Connection::open_with_flags(
            store.state.join("catalog.sqlite"),
            OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .map_err(io::Error::other)?;
        db.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA cache_size=-768;")
            .map_err(io::Error::other)?;
        let observed_writes = writes(store);
        let tx = db.transaction().map_err(io::Error::other)?;
        let revision = tx
            .query_row(
                "SELECT revision FROM browse_state WHERE policy=?
            AND NOT EXISTS (SELECT 1 FROM browse_systems WHERE dirty=1)
            AND EXISTS (SELECT 1 FROM binding WHERE roms=? AND data=? AND state=?)",
                params![
                    policy(extensions),
                    store.roots[0],
                    store.roots[1],
                    store.roots[2]
                ],
                |r| r.get(0),
            )
            .optional()
            .map_err(io::Error::other)?
            .ok_or(io::ErrorKind::NotFound)?;
        let blocks = blocks::Blocks::load(&tx).map_err(io::Error::other)?;
        tx.commit().map_err(io::Error::other)?;
        Ok(AllGamesView {
            db,
            catalog: self.clone(),
            revision,
            epoch,
            blocks,
            derived_len: None,
            search: None,
            frozen: false,
            screen,
            start: 0,
            cards: Vec::new(),
            observed_writes,
            reads: 0,
            decoded: 0,
        })
    }
}

// Seek inside a small block before joining the card fields. No descriptions,
// artwork, game construction or filesystem checks on the card path.
const RANGE: &str = "SELECT e.system,e.path,m.title,a.favorite IS 1,
        coalesce(a.plays,zeroblob(8)),coalesce(m.rating,0)
    FROM (SELECT sort_key,entry_id FROM browse_order WHERE sort_key>=?1
        ORDER BY sort_key LIMIT ?2 OFFSET ?3) b CROSS JOIN entries e USING(entry_id)
    LEFT JOIN metadata m USING(entry_id) LEFT JOIN activity a USING(entry_id)
    ORDER BY b.sort_key";

// There is exactly one writer connection for this session. Sample it *before*
// checking the SQL snapshot; an intervening write just forces another check.
// Never wait on a long import: the WAL reader can validate independently.
fn writes(store: &Store) -> Option<u64> {
    store
        .connection
        .try_lock()
        .ok()
        .map(|db| db.total_changes())
}

impl AllGamesView {
    pub fn len(&self) -> usize {
        self.derived_len.unwrap_or_else(|| self.blocks.len())
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    pub fn revision(&self) -> i64 {
        self.revision
    }

    /// Range queries and cards decoded since opening (for sizing overscan).
    pub fn window_stats(&self) -> (usize, usize) {
        (self.reads, self.decoded)
    }

    fn check(&self, db: &Connection) -> io::Result<()> {
        let store = self.catalog.browse_store()?;
        if store.session.owner.generation.load(Ordering::Acquire) != self.epoch
            || !db
                .prepare_cached("SELECT 1 FROM browse_state WHERE revision=?")
                .and_then(|mut q| q.exists([self.revision]))
                .map_err(io::Error::other)?
        {
            return Err(stale());
        }
        Ok(())
    }

    fn check_cached(&mut self) -> io::Result<()> {
        let store = self.catalog.browse_store()?;
        let current = writes(store);
        if current.is_some()
            && current == self.observed_writes
            && store.session.owner.generation.load(Ordering::Acquire) == self.epoch
        {
            return Ok(());
        }
        self.check(&self.db)?;
        self.observed_writes = current;
        Ok(())
    }

    /// Return at most one screen starting at `first`. Cache one screen on
    /// either side and decode only the newly exposed part on overlapping moves.
    pub fn show(&mut self, first: usize) -> io::Result<&[GameCard]> {
        let end = first.saturating_add(self.screen).min(self.len());
        if first >= end {
            self.check_cached()?;
            return Ok(&[]);
        }
        if first >= self.start && end <= self.start + self.cards.len() {
            self.check_cached()?;
        } else {
            let size = self.len().min(3 * self.screen);
            let start = first.saturating_sub(self.screen).min(self.len() - size);
            let overlap = self.cards.len().saturating_sub(start.abs_diff(self.start));
            let from = if start < self.start {
                start
            } else {
                start + overlap
            };
            let mut cards = self.read(from, size - overlap).map_err(as_io)?;
            self.reads += 1;
            self.decoded += cards.len();
            if start < self.start {
                cards.extend(self.cards.drain(..overlap));
                self.cards = cards;
            } else {
                self.cards.drain(..self.cards.len() - overlap);
                self.cards.extend(cards);
            }
            self.start = start;
        }
        Ok(&self.cards[first - self.start..end - self.start])
    }

    fn read(&self, first: usize, count: usize) -> Result<Vec<GameCard>> {
        let tx = self.db.unchecked_transaction()?;
        self.check(&tx)?;
        let (key, skip) = self.seek(first)?;
        let mut query = tx.prepare_cached(RANGE)?;
        let cards = query
            .query_map(params![key, count as i64, skip as i64], |row| {
                let path = PathBuf::from(row.get_ref(1)?.as_str()?);
                let title = row
                    .get::<_, Option<String>>(2)?
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| {
                        content_stem(&path)
                            .unwrap_or_default()
                            .to_string_lossy()
                            .into_owned()
                    });
                Ok(GameCard {
                    system: row.get(0)?,
                    path,
                    title,
                    favorite: row.get(3)?,
                    plays: u64::from_be_bytes(row.get(4)?),
                    rating: row.get(5)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        if cards.len() != count {
            return Err(invalid("incomplete browse order").into());
        }
        Ok(cards)
    }

    /// Restore by exact portable identity. Returns `None` if no longer eligible.
    pub fn position(&mut self, system: &str, path: &Path) -> io::Result<Option<usize>> {
        self.locate(system, path).map_err(as_io)
    }

    fn locate(&self, system: &str, path: &Path) -> Result<Option<usize>> {
        let tx = self.db.unchecked_transaction()?;
        self.check(&tx)?;
        let mut query = tx.prepare_cached(
            "SELECT sort_key FROM entries JOIN browse_order USING(entry_id)
            WHERE system=? AND path=? AND kind='game'",
        )?;
        let mut rows = query.query([system, &key(path)?])?;
        let Some(row) = rows.next()? else {
            return Ok(None);
        };
        if self.derived_len.is_some() {
            Ok(Some(row.get::<_, i64>(0)? as usize - 1))
        } else {
            Ok(self.blocks.position(&tx, row.get_ref(0)?.as_blob()?)?)
        }
    }

    /// Fetch full selected metadata, including exact source spellings. The
    /// caller must still revalidate the physical target before launch or edit.
    pub fn game(&mut self, card: &GameCard) -> io::Result<Game> {
        let tx = self.db.unchecked_transaction().map_err(io::Error::other)?;
        self.check(&tx)?;
        self.detail(&tx, card).map_err(as_io)
    }

    /// Resolve an ordered subset of one screen in a single read snapshot.
    /// The card cache and the details transaction must agree on the revision.
    pub fn games_at(&mut self, indices: &[usize]) -> io::Result<Vec<Game>> {
        let Some(&first) = indices.first() else {
            return Ok(Vec::new());
        };
        if indices.len() > self.screen || !indices.is_sorted() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let count = self.show(first)?.len();
        if indices.last().unwrap() - first >= count {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let tx = self.db.unchecked_transaction().map_err(io::Error::other)?;
        self.check(&tx)?;
        indices
            .iter()
            .map(|&index| {
                self.detail(&tx, &self.cards[index - self.start])
                    .map_err(as_io)
            })
            .collect()
    }

    fn detail(&self, tx: &Connection, card: &GameCard) -> Result<Game> {
        let path: &str = &key(&card.path)?;
        let directory: String = tx
            .prepare_cached(
                "SELECT directory FROM entries JOIN browse_order USING(entry_id)
            JOIN browse_systems USING(system) WHERE system=? AND path=? AND kind='game'",
            )?
            .query_row([&card.system, path], |r| r.get(0))
            .optional()?
            .ok_or(io::ErrorKind::NotFound)
            .map_err(io::Error::from)?;
        let system = Arc::new(System::new(
            self.catalog.root.join(directory),
            self.catalog.data.clone(),
        ));
        let metadata = projection::get(tx, &card.system, path, false)?;
        Ok(Game::with_metadata(
            system.root.join(path),
            system,
            metadata,
        ))
    }
}
