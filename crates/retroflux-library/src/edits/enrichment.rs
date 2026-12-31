//! ES-DE 6cfa6f8, MetaData.cpp (scrapable fields) and FileData.cpp (media).
//! Unlike RetroArch 4e43908's task_pl_thumbnail_download.c, one existing
//! asset rules out the entire automatic lookup, not just that thumbnail type.

use super::*;

/// Descriptive fields for a single match. No game identity, settings or
/// activity fields are accepted from the provider.
#[derive(Debug, Default)]
pub struct Enrichment {
    pub name: String,
    pub description: Option<String>,
    pub developer: Option<String>,
    pub publisher: Option<String>,
    pub genre: Option<String>,
    pub players: Option<String>,
    /// Normalized score in the range 0–1.
    pub rating: Option<f32>,
    /// ES-DE date in YYYYMMDDT000000 form.
    pub release_date: Option<String>,
    /// Caller-validated static WebP miximage or substitute.
    pub artwork: Option<Vec<u8>>,
}

impl Enrichment {
    pub(super) fn edit<'a>(&self, path: &'a Path) -> io::Result<Edit<'a>> {
        if self.name.trim().is_empty()
            || self.rating.is_some_and(|r| !(0.0..=1.0).contains(&r))
            || self.release_date.as_ref().is_some_and(|date| {
                date.len() != 15
                    || !date.ends_with("T000000")
                    || chrono::NaiveDateTime::parse_from_str(date, TIMESTAMP).is_err()
            })
            || self.artwork.as_ref().is_some_and(Vec::is_empty)
        {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let mut fields = vec![("name", self.name.clone())];
        for (key, value) in [
            ("desc", &self.description),
            ("developer", &self.developer),
            ("publisher", &self.publisher),
            ("genre", &self.genre),
            ("players", &self.players),
            ("releasedate", &self.release_date),
        ] {
            if let Some(value) = value
                && !value.trim().is_empty()
            {
                fields.push((key, value.clone()));
            }
        }
        if let Some(rating) = self.rating {
            fields.push(("rating", rating.to_string()));
        }
        Ok(Edit {
            path,
            folder: false,
            fields,
            increment: None,
        })
    }
}

impl Metadata {
    pub(super) fn curated_for(&self, path: &Path) -> bool {
        content_stem(path)
            .and_then(|s| s.to_str())
            .is_some_and(|stem| self.curated(stem))
    }
}

impl Catalog {
    /// Blocking, read-only preflight. Check before sending a lookup to a provider.
    pub fn needs_metadata(&self, game: &Game) -> io::Result<bool> {
        if game.metadata.curated_for(&game.path) {
            return Ok(false);
        }
        #[cfg(feature = "sqlite-catalog")]
        if let Some(store) = &self.working {
            return Ok(store.needs(self, std::slice::from_ref(game))?[0] == MetadataNeed::Identify);
        }
        let _writer = self.lock_writer()?;
        let relative = self.check_game(game)?;
        let (path, existing) = self.list_metadata(&Path::new("gamelists").join(&game.system.id))?;
        self.eligible(game, relative, &path, existing.as_ref())
    }

    /// Recheck eligibility from disk under the writer. A stale selection or
    /// a competing lookup can no longer replace a populated record.
    pub fn enrich(&self, game: &Game, data: &Enrichment) -> io::Result<Option<Committed>> {
        self.save(game, Update::Enrich(data))
    }

    pub(super) fn eligible(
        &self,
        game: &Game,
        relative: &Path,
        path: &Path,
        existing: Option<&fs::Metadata>,
    ) -> io::Result<bool> {
        let system = &game.system;
        if self.excluded(system, relative)? {
            return Ok(false);
        }
        let Some(meta) = existing.filter(|m| m.len() > 0) else {
            return Ok(true);
        };
        Ok(self.inspect(path, Some(meta), &system.root, &[relative])?[0].eligible())
    }

    pub(super) fn excluded(&self, system: &System, relative: &Path) -> io::Result<bool> {
        Ok(relative
            .ancestors()
            .skip(1)
            .any(|dir| discovery::disabled(&system.root.join(dir)))
            || media::has_artwork(&self.data, &system.id, relative)?)
    }

    pub(super) fn stage_artwork(
        &self,
        game: &Game,
        relative: &Path,
        bytes: &[u8],
    ) -> io::Result<(NamedTempFile, PathBuf)> {
        let dir = self.writable_directory(
            &Path::new("downloaded_media")
                .join(&game.system.id)
                .join("miximages")
                .join(relative.parent().unwrap()),
        )?;
        let destination = dir
            .join(content_stem(relative).unwrap())
            .with_added_extension("webp");
        let mut file = NamedTempFile::new_in(dir)?;
        file.write_all(bytes)?;
        file.as_file().sync_all()?;
        let mut readback = Checked::new(file.reopen()?);
        io::copy(&mut readback, &mut io::sink())?;
        if readback.hash.finalize() != blake3::hash(bytes) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "staged artwork changed",
            ));
        }
        Ok((file, destination))
    }
}
