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
        if scope == GameScope::All && order == GameOrder::Default && self.derived_len.is_none() {
            return Ok(self);
        }
        self.derived_len = self.build(&scope, &order).map_err(as_io)?;
        self.start = 0;
        self.cards.clear();
        Ok(self)
    }

    fn build(&self, scope: &GameScope, order: &GameOrder) -> Result<Option<usize>> {
        let tx = self.db.unchecked_transaction()?;
        self.check(&tx)?;
        if self.derived_len.is_some() {
            tx.execute_batch("DROP TABLE temp.browse_order")?;
        }
        if *scope == GameScope::All && *order == GameOrder::Default {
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

fn populate(db: &Connection, scope: &GameScope, order: &GameOrder) -> Result<usize> {
    let mut source = String::from("main.browse_order");
    let mut filter = "1";
    let mut ties = "b.sort_key";
    match scope {
        GameScope::All => (),
        GameScope::Favorites => filter = "a.favorite=1",
        GameScope::Recent(limit) => {
            // Match the partial recent index and avoid signed casts for u64 counters.
            let limit = i64::try_from(*limit).unwrap_or(i64::MAX);
            source = format!(
                "(SELECT b.entry_id,b.sort_key FROM activity a JOIN main.browse_order b USING(entry_id)
                WHERE a.plays > x'0000000000000000' ORDER BY {RECENT} LIMIT {limit})"
            );
            ties = RECENT;
        }
    }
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
        WHERE {filter} AND {predicate} ORDER BY {primary} {ties}"
    );
    let GameOrder::Search(term) = order else {
        return Ok(db.execute(
            &format!("INSERT INTO temp.browse_order(entry_id) SELECT b.entry_id {from}"),
            [],
        )?);
    };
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
        let name = row.get_ref(1)?.as_str_or_null()?.filter(|s| !s.is_empty());
        let title = match name {
            Some(name) => name,
            None => content_stem(Path::new(row.get_ref(2)?.as_str()?))
                .and_then(|s| s.to_str())
                .unwrap_or_default(),
        };
        if title.to_uppercase().contains(&term) {
            count += insert.execute([row.get::<_, i64>(0)?])?;
        }
    }
    Ok(count)
}
