use std::collections::HashMap;
use std::io::Read;
use std::path::Path;
use std::{fs, io};

pub(crate) fn kind(path: &Path) -> io::Result<Option<fs::FileType>> {
    match fs::symlink_metadata(path) {
        Ok(meta) => Ok(Some(meta.file_type())),
        Err(e)
            if matches!(
                e.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::InvalidFilename
            ) =>
        {
            Ok(None)
        }
        Err(e) => Err(e),
    }
}

pub(crate) fn text(path: &Path) -> io::Result<String> {
    const LIMIT: u64 = 1024 * 1024;
    let mut text = String::new();
    fs::File::open(path)?
        .take(LIMIT + 1)
        .read_to_string(&mut text)?;
    if text.len() as u64 > LIMIT {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "library text exceeds 1 MiB",
        ));
    }
    Ok(text)
}

#[derive(Default)]
pub(crate) struct Aliases(HashMap<String, String>);

impl Aliases {
    pub(crate) fn read(dir: &Path) -> io::Result<Self> {
        let path = dir.join("map.txt");
        if !kind(&path)?.is_some_and(|k| k.is_file()) {
            return Ok(Self::default());
        }
        let mut aliases = Self::default();
        for line in text(&path)?.lines() {
            // One label can be expanded many times in a list with duplicates.
            if let Some((file, label)) = line.split_once('\t')
                && !label.is_empty()
                && label.len() <= 1024
            {
                aliases.0.insert(file.to_owned(), label.to_owned());
            }
        }
        Ok(aliases)
    }

    pub(crate) fn get(&self, path: &Path) -> Option<&str> {
        self.0.get(path.file_name()?.to_str()?).map(String::as_str)
    }
}
