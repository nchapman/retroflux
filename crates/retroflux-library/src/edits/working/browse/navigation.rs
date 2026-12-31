//! Navigation that cannot be resolved from just the visible cards.
use super::*;

impl AllGamesView {
    /// Recover an opaque launcher history key without persisting raw paths.
    /// Streams library-relative paths once on restore. Prefer `position` for
    /// ordinary in-session navigation, where the identity is already known.
    pub fn find_path(&self, mut matches: impl FnMut(&Path) -> bool) -> io::Result<Option<usize>> {
        let mut find = || -> Result<Option<usize>> {
            let tx = self.db.unchecked_transaction()?;
            self.check(&tx)?;
            let mut query = tx.prepare(
                "SELECT s.directory,e.path FROM browse_order b
                CROSS JOIN entries e USING(entry_id) CROSS JOIN browse_systems s USING(system)
                ORDER BY b.sort_key",
            )?;
            let mut rows = query.query([])?;
            let mut index = 0;
            while let Some(row) = rows.next()? {
                let path = Path::new(row.get_ref(0)?.as_str()?).join(row.get_ref(1)?.as_str()?);
                if matches(&path) {
                    return Ok(Some(index));
                }
                index += 1;
            }
            Ok(None)
        };
        find().map_err(as_io)
    }

    /// Start of the next title group, or the group containing the previous
    /// row. Seek to the cursor first; stream only until the initial changes.
    pub fn title_group(&self, index: usize, forward: bool) -> io::Result<usize> {
        self.group(index, forward).map_err(as_io)
    }

    fn group(&self, index: usize, forward: bool) -> Result<usize> {
        let tx = self.db.unchecked_transaction()?;
        self.check(&tx)?;
        if index >= self.len() {
            return Err(io::Error::from(io::ErrorKind::InvalidInput).into());
        }
        let start = if forward {
            index
        } else {
            index.saturating_sub(1)
        };
        let (key, skip) = self
            .blocks
            .seek(start)
            .ok_or(io::ErrorKind::InvalidInput)
            .map_err(io::Error::from)?;
        // Original case matters (an uppercase expansion may begin with a
        // different letter). Nonletters form a single contiguous group.
        let (op, order) = if forward {
            (">=", "ASC")
        } else {
            ("<=", "DESC")
        };
        let mut query = tx.prepare_cached(&format!("SELECT coalesce(nullif(m.sort_title,''),nullif(m.title,'')),e.path
            FROM browse_order b CROSS JOIN entries e USING(entry_id) LEFT JOIN metadata m USING(entry_id)
            WHERE b.sort_key {op} (SELECT sort_key FROM browse_order WHERE sort_key>=?1
                ORDER BY sort_key LIMIT 1 OFFSET ?2) ORDER BY b.sort_key {order}"))?;
        let mut rows = query.query(params![key, skip as i64])?;
        let mut initial = None;
        let mut distance = 0;
        while let Some(row) = rows.next()? {
            let title = row.get::<_, Option<String>>(0)?.unwrap_or_default();
            let first = if title.is_empty() {
                content_stem(Path::new(row.get_ref(1)?.as_str()?))
                    .unwrap_or_default()
                    .to_string_lossy()
                    .chars()
                    .next()
            } else {
                title.chars().next()
            };
            let letter = first
                .filter(|c| c.is_alphabetic())
                .and_then(|c| c.to_lowercase().next());
            if *initial.get_or_insert(letter) != letter {
                return Ok(if forward {
                    index + distance
                } else {
                    index - distance
                });
            }
            distance += 1;
        }
        Ok(if forward { index } else { 0 })
    }

    /// Count favorite members, excluding ineligible games just like `len`.
    pub fn favorites(&self) -> io::Result<usize> {
        let count = || -> Result<usize> {
            let tx = self.db.unchecked_transaction()?;
            self.check(&tx)?;
            Ok(tx
                .query_row(
                    "SELECT count(*) FROM activity JOIN browse_order USING(entry_id)
                WHERE favorite=1",
                    [],
                    |row| row.get::<_, i64>(0),
                )?
                .try_into()?)
        };
        count().map_err(as_io)
    }
}
