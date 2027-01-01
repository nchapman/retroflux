//! A connection-local rank index for alternate views. Keep only IDs and
//! positions; the window still reads cards from the published projections.
use super::*;
use rusqlite::types::ValueRef;

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum GameScope {
    All,
    Favorites,
    Recent(usize),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum GameOrder {
    Default,
    FavoritesFirst,
    RecentlyPlayed,
    MostPlayed,
    PlayTime,
    Rating,
    Completed,
    Unplayed,
    Search(String),
}

// The suffix after the uppercased title is the physical path encoded by
// component (index::order_key), exactly the tie breaker in Game::recent_key.
const RECENT: &str = "coalesce(a.last_played,'0') DESC, substr(b.sort_key,instr(b.sort_key,x'00'))";

impl AllGamesView {
    /// Replace the scope and arrangement of this revision. Recent selects
    /// its newest played games *before* applying any sort or filter.
    pub fn query(mut self, scope: GameScope, order: GameOrder) -> io::Result<Self> {
        if scope == GameScope::All
            && order == GameOrder::Default
            && self.derived_len.is_none()
            && !self.frozen
        {
            return Ok(self);
        }
        self.derived_len = self.build(&scope, &order).map_err(as_io)?;
        self.search = match order {
            GameOrder::Search(term) => Some((scope, term.to_uppercase())),
            _ => None,
        };
        self.frozen = false;
        self.start = 0;
        self.cards.clear();
        Ok(self)
    }

    fn build(&mut self, scope: &GameScope, order: &GameOrder) -> Result<Option<usize>> {
        let tx = self.db.unchecked_transaction()?;
        self.check(&tx)?;
        if self.frozen {
            tx.execute_batch("DROP VIEW temp.browse_order; DROP TABLE temp.original_keys;")?;
        }
        if matches!(
            self.search,
            Some((GameScope::Recent(_) | GameScope::Favorites, _))
        ) {
            tx.execute_batch("DROP TABLE temp.search_scope")?;
        }
        if self.derived_len.is_some() {
            tx.execute_batch("DROP TABLE temp.browse_order")?;
        }
        if *scope == GameScope::All && *order == GameOrder::Default {
            // A live query can retain its ranks while the main index moves.
            self.blocks = blocks::Blocks::load(&tx)?;
            tx.commit()?;
            return Ok(None);
        }
        // Only this view owns this reader. Shadow main.browse_order here so all
        // card, detail and navigation statements see exactly the same members.
        // Automatic rowids assign consecutive one-based ranks in insertion order.
        tx.execute_batch(
            "CREATE TEMP TABLE browse_order(
                sort_key INTEGER PRIMARY KEY, entry_id INTEGER NOT NULL UNIQUE)",
        )?;
        let count = populate(&tx, scope, order)?;
        if *scope == GameScope::Favorites {
            tx.execute_batch("DROP TABLE temp.favorite_discs")?;
        }
        tx.commit()?;
        Ok(Some(count))
    }

    pub(super) fn seek(&self, position: usize) -> Result<(ValueRef<'_>, usize)> {
        if self.derived_len.is_some() {
            return Ok((ValueRef::Integer(position as i64 + 1), 0));
        }
        let (key, skip) = self
            .blocks
            .seek(position)
            .ok_or_else(|| invalid("missing browse block"))?;
        Ok((ValueRef::Blob(key), skip))
    }
}

// Start with nominations from the partial activity indexes, never a scan of
// every present file. Grouping changes All Games, not the nominated identity.
const ACTIVITY: &str = "FROM activity a CROSS JOIN entries e USING(entry_id)
    CROSS JOIN browse_systems s USING(system) LEFT JOIN main.browse_order b USING(entry_id)
    LEFT JOIN metadata m USING(entry_id)";

// Scan::playlists reconciles eligible siblings in each visited directory. An
// unvisited subtree can retain old edges, so require a visible chain to the
// current system. The playlist itself needn't count as a game.
const GROUPED: &str = "e.present=1 AND m.hidden IS NOT 1 AND m.exclude_from_counts IS NOT 1
    AND EXISTS(SELECT 1 FROM playlist_discs WHERE disc_id=e.entry_id)
    AND NOT EXISTS(
        WITH RECURSIVE parents(id) AS (
            SELECT e.parent_id UNION ALL
            SELECT p.parent_id FROM parents JOIN entries p ON p.entry_id=parents.id
        )
        SELECT 1 FROM parents JOIN entries p ON p.entry_id=parents.id
        LEFT JOIN metadata pm ON pm.entry_id=p.entry_id
        LEFT JOIN directories d ON d.system=p.system AND d.path=p.path
        WHERE p.present IS NOT 1 OR pm.hidden=1 OR d.excluded IS NOT 0
    )";

// Only grouped favorites need new Unicode title keys. Stream these into the
// reader's scratch database; the ordinary favorites already have keys.
fn favorite_discs(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TEMP TABLE favorite_discs(entry_id INTEGER PRIMARY KEY, sort_key BLOB NOT NULL)",
    )?;
    let mut query = db.prepare(&format!(
        "SELECT a.entry_id,s.directory,e.path,coalesce(nullif(m.sort_title,''),nullif(m.title,''))
         {ACTIVITY} WHERE a.favorite=1 AND b.entry_id IS NULL AND {GROUPED}"
    ))?;
    let mut rows = query.query([])?;
    let mut insert = db.prepare("INSERT INTO temp.favorite_discs VALUES(?,?)")?;
    while let Some(row) = rows.next()? {
        let path = row.get_ref(2)?.as_str()?;
        let title = row.get_ref(3)?.as_str_or_null()?.unwrap_or_else(|| {
            content_stem(Path::new(path))
                .and_then(|s| s.to_str())
                .unwrap_or_default()
        });
        let sort = index::order_key(title, row.get_ref(1)?.as_str()?, path)?;
        insert.execute(params![row.get::<_, i64>(0)?, sort])?;
    }
    Ok(())
}

fn populate(db: &Connection, scope: &GameScope, order: &GameOrder) -> Result<usize> {
    let mut ties = "b.sort_key";
    let source = match scope {
        GameScope::All => String::from("main.browse_order"),
        GameScope::Favorites => {
            favorite_discs(db)?;
            String::from(
                "(SELECT b.entry_id,b.sort_key FROM activity a CROSS JOIN main.browse_order b USING(entry_id)
                  WHERE a.favorite=1 UNION ALL SELECT entry_id,sort_key FROM temp.favorite_discs)",
            )
        }
        GameScope::Recent(limit) => {
            // Recent needs only the path suffix of order_key. Keep the partial
            // activity index and compare components before applying the cutoff.
            let limit = i64::try_from(*limit).unwrap_or(i64::MAX);
            ties = RECENT;
            format!(
                "(SELECT a.entry_id,
                    CAST(x'00'||s.directory||x'00'||replace(e.path,'/',char(0)) AS BLOB) AS sort_key
                  {ACTIVITY} WHERE a.plays > x'0000000000000000'
                    AND (b.entry_id IS NOT NULL OR ({GROUPED}))
                  ORDER BY coalesce(a.last_played,'0') DESC,sort_key LIMIT {limit})"
            )
        }
    };
    let mut predicate = "1";
    let primary = match order {
        GameOrder::Default | GameOrder::Search(_) => "",
        GameOrder::FavoritesFirst => "(a.favorite IS 1) DESC,",
        GameOrder::RecentlyPlayed => {
            ties = RECENT;
            ""
        }
        GameOrder::MostPlayed => "coalesce(a.plays,zeroblob(8)) DESC,",
        GameOrder::PlayTime => "coalesce(a.seconds,zeroblob(8)) DESC,",
        GameOrder::Rating => "coalesce(m.rating,0) DESC,",
        GameOrder::Completed => {
            predicate = "m.completed=1";
            ""
        }
        GameOrder::Unplayed => {
            predicate = "coalesce(a.plays,zeroblob(8))=zeroblob(8)";
            ""
        }
    };
    let from = format!(
        "FROM {source} b LEFT JOIN activity a USING(entry_id)
        LEFT JOIN metadata m USING(entry_id)
        WHERE {predicate} ORDER BY {primary} {ties}"
    );
    let GameOrder::Search(term) = order else {
        return Ok(db.execute(
            &format!("INSERT INTO temp.browse_order(entry_id) SELECT b.entry_id {from}"),
            [],
        )?);
    };
    // Preserve the exact pre-filter membership for a live title search.
    // For All Games the main index already provides it; for Recent the
    // cutoff must be applied before the title test, even on a later fill.
    if *scope != GameScope::All {
        db.execute_batch("CREATE TEMP TABLE search_scope(entry_id INTEGER PRIMARY KEY)")?;
        db.execute(
            &format!("INSERT INTO search_scope SELECT entry_id FROM {source}"),
            [],
        )?;
    }
    // SQLite's built-in upper() is ASCII only. Stream display titles (not
    // sort names), including the same compressed-file fallback as cards.
    let term = term.to_uppercase();
    let mut query = db.prepare(&format!(
        "SELECT b.entry_id,m.title,(SELECT path FROM entries WHERE entry_id=b.entry_id) {from}"
    ))?;
    let mut rows = query.query([])?;
    let mut insert = db.prepare("INSERT INTO temp.browse_order(entry_id) VALUES(?)")?;
    let mut count = 0;
    while let Some(row) = rows.next()? {
        if matches_title(row, &term)? {
            count += insert.execute([row.get::<_, i64>(0)?])?;
        }
    }
    Ok(count)
}

// Both initial and incremental queries supply (id or membership, title, path).
pub(super) fn matches_title(row: &rusqlite::Row<'_>, term: &str) -> Result<bool> {
    let name = row.get_ref(1)?.as_str_or_null()?.filter(|s| !s.is_empty());
    let title = match name {
        Some(name) => name,
        None => content_stem(Path::new(row.get_ref(2)?.as_str()?))
            .and_then(|s| s.to_str())
            .unwrap_or_default(),
    };
    Ok(title.to_uppercase().contains(term))
}

impl AllGamesView {
    pub(super) fn search_table(&self) -> Option<&'static str> {
        match self.search.as_ref()?.0 {
            GameScope::All => Some("main.browse_order"),
            GameScope::Recent(_) | GameScope::Favorites => Some("temp.search_scope"),
        }
    }

    /// Check a library-relative path against the scope *before* a title search.
    /// Distinguishes a rename from a missing or newly ineligible physical game.
    pub fn search_scope_contains(&self, path: &Path) -> io::Result<bool> {
        let mut parts = path.components();
        let directory = parts
            .next()
            .and_then(|p| p.as_os_str().to_str())
            .ok_or(io::ErrorKind::InvalidInput)?;
        let path = key(parts.as_path())?;
        let scope = self.search_table().ok_or(io::ErrorKind::InvalidInput)?;
        let tx = self.db.unchecked_transaction().map_err(io::Error::other)?;
        self.check(&tx)?;
        tx.prepare_cached(&format!(
            "SELECT 1 FROM browse_systems s CROSS JOIN entries e USING(system)
            CROSS JOIN {scope} USING(entry_id) WHERE s.directory=? AND e.path=? AND e.kind='game'"
        ))
        .and_then(|mut q| q.exists(params![directory, path.as_ref()]))
        .map_err(io::Error::other)
    }
}
