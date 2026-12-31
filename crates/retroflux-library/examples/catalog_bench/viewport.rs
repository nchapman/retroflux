//! SQLite-only read experiment for an immutable All Games revision. The
//! extra table lives exclusively in the benchmark's disposable working DB.
use super::*;
use rusqlite::{Connection, OpenFlags, params};

const SCREEN: usize = 16;

// The importer supplies actual browser order, including Unicode sort titles,
// path ties, hidden ancestors and playlist grouping. The disposable order
// stores only IDs. Fetch card data from the actual normalized tables.
fn index(db: &mut Connection, games: &[Game]) -> rusqlite::Result<()> {
    db.execute_batch("PRAGMA synchronous=EXTRA; PRAGMA cache_size=-768;")?;
    let tx = db.transaction()?;
    tx.execute_batch(
        "CREATE TABLE all_games (
             position INTEGER PRIMARY KEY, entry_id INTEGER NOT NULL UNIQUE REFERENCES entries
         ) STRICT;",
    )?;
    {
        let mut add = tx.prepare(
            "INSERT INTO all_games VALUES(?,(SELECT entry_id FROM entries
            WHERE system=? AND path=? AND kind='game' AND present=1))",
        )?;
        for (i, game) in games.iter().enumerate() {
            let path = game.path.strip_prefix(&game.system.root).unwrap();
            add.execute(params![i as i64, game.system.id, path.to_str().unwrap()])?;
        }
    }
    tx.commit()
}

#[derive(Debug, PartialEq)]
struct Card {
    system: String,
    path: String,
    title: String,
    favorite: bool,
    plays: u64,
    rating: f32,
}

const RANGE: &str = "SELECT e.system,e.path,m.title,t.favorite IS 1,
        coalesce(t.plays,zeroblob(8)),coalesce(m.rating,0)
    FROM all_games a JOIN entries e USING(entry_id)
    LEFT JOIN metadata m USING(entry_id) LEFT JOIN activity t USING(entry_id)
    WHERE a.position>=? AND a.position<? ORDER BY a.position";

struct Window {
    total: usize,
    start: usize,
    cards: Vec<Card>,
    reads: usize,
    decoded: usize,
}

impl Window {
    fn open(db: &Connection) -> rusqlite::Result<Self> {
        // Dense positions within this revision. No COUNT(*) on a scroll.
        let total = db.query_row(
            "SELECT coalesce(max(position)+1,0) FROM all_games",
            [],
            |r| Ok(r.get::<_, u32>(0)? as usize),
        )?;
        Ok(Self {
            total,
            start: 0,
            cards: Vec::new(),
            reads: 0,
            decoded: 0,
        })
    }

    // Read a screen ahead and behind. A jump replaces the window in one
    // seek, independent of distance. A cache hit does no SQL at all.
    fn show(&mut self, db: &Connection, first: usize) -> rusqlite::Result<&[Card]> {
        let first = first.min(self.total);
        let end = (first + SCREEN).min(self.total);
        if first == end {
            return Ok(&[]);
        }
        if first < self.start || end > self.start + self.cards.len() {
            // Keep a fixed-size window so a move in either direction
            // needs at most one range read. Never decode the overlap again.
            let size = self.total.min(3 * SCREEN);
            let start = first.saturating_sub(SCREEN).min(self.total - size);
            let overlap = self.cards.len().saturating_sub(start.abs_diff(self.start));
            let (from, to) = if start < self.start {
                (start, start + size - overlap)
            } else {
                (start + overlap, start + size)
            };
            let mut query = db.prepare_cached(RANGE)?;
            let mut cards = query
                .query_map(params![from as i64, to as i64], |row| {
                    let path: String = row.get(1)?;
                    let title = row.get::<_, Option<String>>(2)?.unwrap_or_else(|| {
                        retroflux_library::content_stem(Path::new(&path))
                            .unwrap_or_default()
                            .to_string_lossy()
                            .into_owned()
                    });
                    Ok(Card {
                        system: row.get(0)?,
                        path,
                        title,
                        favorite: row.get(3)?,
                        plays: u64::from_be_bytes(row.get(4)?),
                        rating: row.get(5)?,
                    })
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            assert_eq!(cards.len(), to - from, "incomplete indexed view");
            self.decoded += cards.len();
            if start < self.start {
                cards.extend(self.cards.drain(..overlap));
                self.cards = cards;
            } else {
                self.cards.drain(..self.cards.len() - overlap);
                self.cards.extend(cards);
            }
            self.start = start;
            self.reads += 1;
        }
        Ok(&self.cards[first - self.start..end - self.start])
    }
}

fn position(db: &Connection, card: &Card) -> rusqlite::Result<usize> {
    db.query_row(
        "SELECT position FROM entries JOIN all_games USING(entry_id)
         WHERE system=? AND path=? AND kind='game'",
        params![card.system, card.path],
        |r| Ok(r.get::<_, u32>(0)? as usize),
    )
}

fn verify(db: &Connection, oracle: &Catalog) -> io::Result<()> {
    // This is the current reader's time to produce a usable All Games
    // listing, not an XML parser microbenchmark.
    let expected = measure("Direct XML full All Games", || {
        oracle.all_games_report(SYSTEMS)
    })?;
    assert_eq!(expected.skipped_systems, 0);
    let mut view = Window::open(db).map_err(io::Error::other)?;
    assert_eq!(expected.games.len(), view.total);
    for first in (0..view.total).step_by(SCREEN) {
        let cards = view.show(db, first).map_err(io::Error::other)?;
        for (i, card) in cards.iter().enumerate() {
            let game = &expected.games[first + i];
            assert_eq!(game.system.id, card.system);
            assert_eq!(game.path, game.system.root.join(&card.path));
            assert_eq!(game.name, card.title);
            assert_eq!(game.is_favorite(), card.favorite);
            assert_eq!(game.play_count(), card.plays);
            assert_eq!(game.metadata.rating(), card.rating);
        }
    }
    Ok(())
}

fn open(path: &Path) -> io::Result<Connection> {
    let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(io::Error::other)?;
    db.execute_batch("PRAGMA cache_size=-768;")
        .map_err(io::Error::other)?;
    Ok(db)
}

pub(super) fn benchmark(count: usize) -> io::Result<()> {
    let home = tempfile::tempdir()?;
    generate(home.path(), count)?;
    let state = tempfile::tempdir_in(home.path())?;
    let path = state.path().join("catalog.sqlite");
    let root = home.path().join("ROMs");
    let games = measure("Working import + All Games order", || {
        let catalog = Catalog::open_working(root.clone(), Default::default(), state.path())?;
        let list = catalog.all_games_report(SYSTEMS)?;
        assert_eq!(list.skipped_systems, 0);
        assert_eq!(list.games.len(), count * 2);
        catalog.flush_working()?;
        Ok(list.games)
    })?;
    let bytes = path.metadata()?.len();
    measure("Persist positions + close", || {
        let mut db = Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_WRITE)
            .map_err(io::Error::other)?;
        index(&mut db, &games).map_err(io::Error::other)
    })?;
    drop(games);
    println!("Added {} bytes", path.metadata()?.len() - bytes);
    // No Catalog, original entries, XML or ROM paths participate in reads.
    let db = measure("Reopen read-only database", || open(&path))?;
    let mut view = measure("Length + first viewport", || {
        let mut view = Window::open(&db).map_err(io::Error::other)?;
        view.show(&db, 0).map_err(io::Error::other)?;
        Ok(view)
    })?;
    let last = view.total.saturating_sub(SCREEN);
    let steps = last.min(256);
    measure("Scroll one row at a time", || {
        for first in 1..=steps {
            std::hint::black_box(view.show(&db, first).map_err(io::Error::other)?);
        }
        Ok(())
    })?;
    println!(
        "{steps} moves + first view: {} reads, {} cards decoded",
        view.reads, view.decoded
    );
    if last > steps {
        measure("Jump to final screen", || {
            view.show(&db, last).map_err(io::Error::other)?;
            Ok(())
        })?;
    }
    measure("Restore last game by identity", || {
        let card = view.cards.last().unwrap();
        assert_eq!(
            position(&db, card).map_err(io::Error::other)?,
            view.total - 1
        );
        Ok(())
    })?;
    // Alternate between distant regions so the jump distribution never
    // includes hits on the existing window. No simulated think time.
    if last >= 12 * SCREEN {
        let mut samples = [Duration::ZERO; 100];
        for (i, elapsed) in samples.iter_mut().enumerate() {
            let offset = (i * 7919) % (last / 3);
            let first = if i % 2 == 0 { offset } else { last - offset };
            let before = view.reads;
            let now = Instant::now();
            std::hint::black_box(view.show(&db, first).map_err(io::Error::other)?);
            *elapsed = now.elapsed();
            assert_eq!(view.reads, before + 1);
        }
        samples.sort_unstable();
        println!(
            "100 uncached windows: p50={:.3?}, p95={:.3?}, max={:.3?}",
            samples[49], samples[94], samples[99]
        );
    }
    verify(&db, &Catalog::new(root, Default::default()))?;
    println!("Verified {} cards against direct XML", view.total);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::StatementStatus;

    #[test]
    fn mixed_system_cards_match_xml() -> io::Result<()> {
        benchmark(67)
    }

    #[test]
    fn deep_jumps_are_bounded_and_nearby_steps_hit_memory() -> rusqlite::Result<()> {
        let mut db = Connection::open_in_memory()?;
        db.execute_batch(include_str!("../../../../schemas/es-de/catalog.sql"))?;
        index(&mut db, &[])?;
        assert!(Window::open(&db)?.show(&db, 0)?.is_empty());
        db.execute_batch(
            "INSERT INTO systems(system) VALUES('gb');
            WITH RECURSIVE seq(i) AS (VALUES(0) UNION ALL SELECT i+1 FROM seq WHERE i<9999)
            INSERT INTO entries(entry_id,system,path,kind) SELECT i+1,'gb',i||'.gb','game' FROM seq;
            INSERT INTO all_games SELECT entry_id-1,entry_id FROM entries;
            INSERT INTO metadata(entry_id,title) SELECT entry_id,'Duplicate' FROM entries;
            INSERT INTO activity(entry_id,favorite) VALUES(10000,1);",
        )?;
        let mut view = Window::open(&db)?;
        assert_eq!(view.show(&db, 0)?.len(), SCREEN);
        let steps = || {
            db.prepare_cached(RANGE)
                .unwrap()
                .reset_status(StatementStatus::VmStep)
        };
        let start = steps();
        assert!(start > 0);
        assert_eq!(view.show(&db, 1)?[0].path, "1.gb");
        assert_eq!(steps(), 0);
        let last = view.total - SCREEN;
        let tail = view.show(&db, last)?.last().unwrap();
        assert!(tail.favorite);
        assert_eq!(position(&db, tail)?, 9999);
        assert!(
            steps() < start * 2,
            "jump must seek instead of walking skipped rows"
        );
        assert_eq!(
            view.show(&db, last - 1)?[0].path,
            format!("{}.gb", last - 1)
        );
        assert_eq!(view.reads, 2);
        assert_eq!(view.show(&db, 9999)?.len(), 1);
        assert!(view.show(&db, usize::MAX)?.is_empty());
        let mut view = Window::open(&db)?;
        for first in (0..=256).chain((0..256).rev()) {
            let screen = view.show(&db, first)?;
            assert_eq!(screen.first().unwrap().path, format!("{first}.gb"));
            assert_eq!(
                screen.last().unwrap().path,
                format!("{}.gb", first + SCREEN - 1)
            );
            assert!(view.cards.len() <= 3 * SCREEN);
        }
        assert!(view.decoded <= 512 + 3 * SCREEN);
        Ok(())
    }
}
