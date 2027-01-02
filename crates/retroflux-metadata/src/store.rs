use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::{fs, io};

use serde::{Deserialize, Serialize};
use tempfile::NamedTempFile;

use super::{JobId, Scope};

pub(crate) const MAX_JOBS: usize = 32;
const MAX_BYTES: u64 = 32 * 1024;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Intent {
    pub id: JobId,
    pub scope: Scope,
    pub paused: bool,
}

pub(crate) fn valid_scope(scope: &Scope) -> bool {
    match scope {
        Scope::Library => true,
        Scope::System(id) => {
            id.len() <= 255
                && !id.trim().is_empty()
                && !id.starts_with('.')
                && !id.contains(['/', '\\', ':'])
                && !id.contains(char::is_control)
        }
    }
}

fn validate(jobs: &[Intent]) -> io::Result<()> {
    if jobs.len() > MAX_JOBS
        || jobs.iter().enumerate().any(|(i, job)| {
            job.id == 0
                || !valid_scope(&job.scope)
                || jobs[..i].iter().any(|other| other.id == job.id)
        })
    {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(())
}

fn canonical_dir(path: &Path) -> io::Result<PathBuf> {
    if !path.symlink_metadata()?.is_dir() {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    path.canonicalize()
}

// A fresh library need not have an ES-DE tree. Resolve the existing prefix
// without creating portable state or mistaking a dangling link for absence.
fn data_path(data: &Path) -> io::Result<PathBuf> {
    let data = std::path::absolute(data)?;
    let mut prefix = data.as_path();
    loop {
        match canonical_dir(prefix) {
            Ok(dir) if prefix == data => return Ok(dir),
            Ok(dir) => return Ok(dir.join(data.strip_prefix(prefix).unwrap())),
            Err(e) if e.kind() == io::ErrorKind::NotFound && prefix.file_name().is_some() => {
                prefix = prefix.parent().unwrap();
            }
            Err(e) => return Err(e),
        }
    }
}

fn create_dir(path: &Path) -> io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    match builder.create(path) {
        Ok(()) => {
            #[cfg(unix)]
            fs::File::open(path.parent().unwrap())?.sync_all()?;
        }
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e),
    }
    if canonical_dir(path)? != path {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(())
}

pub(crate) fn directory(root: &Path, base: &Path, data: &Path) -> io::Result<PathBuf> {
    let root = canonical_dir(root)?;
    let data = data_path(data)?;
    let local = canonical_dir(base)?.join(".retroflux");
    let mut hash = blake3::Hasher::new();
    for tree in [&root, &data] {
        if local.starts_with(tree) || tree.starts_with(&local) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        hash.update(tree.as_os_str().as_encoded_bytes());
        hash.update(b"\0");
    }
    let dir = local.join(format!("metadata-{}", hash.finalize()));
    create_dir(&local)?;
    create_dir(&dir)?;
    Ok(dir)
}

fn jobs_path(dir: &Path) -> io::Result<PathBuf> {
    if canonical_dir(dir)? != dir {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let path = dir.join("jobs.json");
    match path.symlink_metadata() {
        Ok(meta) if meta.is_file() => Ok(path),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(path),
        Err(e) => Err(e),
        _ => Err(io::ErrorKind::PermissionDenied.into()),
    }
}

pub(crate) fn load(dir: &Path) -> io::Result<Vec<Intent>> {
    let file = match fs::File::open(jobs_path(dir)?) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    let mut bytes = Vec::new();
    file.take(MAX_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let jobs: Vec<Intent> = serde_json::from_slice(&bytes)?;
    validate(&jobs)?;
    Ok(jobs)
}

pub(crate) fn save(dir: &Path, jobs: &[Intent]) -> io::Result<()> {
    validate(jobs)?;
    let path = jobs_path(dir)?;
    let bytes = serde_json::to_vec(jobs)?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut temp = NamedTempFile::new_in(dir)?;
    temp.write_all(&bytes)?;
    temp.as_file().sync_all()?;
    temp.persist(path)?;
    #[cfg(unix)]
    fs::File::open(dir)?.sync_all()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> (tempfile::TempDir, PathBuf) {
        let base = tempfile::tempdir().unwrap();
        let root = base.path().join("ROMs");
        fs::create_dir(&root).unwrap();
        let dir = directory(&root, base.path(), &base.path().join("ES-DE")).unwrap();
        (base, dir)
    }

    #[test]
    fn identity_includes_both_trees_and_survives_first_publication() {
        let (home, dir) = fixture();
        let base = home.path();
        let root = base.join("ROMs");
        let data = base.join("ES-DE");
        fs::create_dir(&data).unwrap();
        assert_eq!(directory(&root, base, &data).unwrap(), dir);
        assert_ne!(directory(&root, base, &base.join("other")).unwrap(), dir);
        assert_ne!(directory(&data, base, &root).unwrap(), dir);
        assert!(directory(&root, &root, &data).is_err());
        assert!(directory(&root, &data, &data).is_err());
        assert!(directory(&root, base, &dir.join("data")).is_err());
    }

    #[test]
    fn replace_complete_intent_or_keep_previous_snapshot() {
        let (_home, dir) = fixture();
        assert!(load(&dir).unwrap().is_empty());
        let job = Intent {
            id: u64::MAX,
            scope: Scope::System("Pocket (gb)".into()),
            paused: true,
        };
        save(&dir, std::slice::from_ref(&job)).unwrap();
        assert!(save(&dir, &[job.clone(), job.clone()]).is_err());
        let jobs = load(&dir).unwrap();
        assert_eq!(jobs.len(), 1);
        assert_eq!(jobs[0].id, job.id);
        assert_eq!(jobs[0].scope, job.scope);
        assert!(jobs[0].paused);
        save(&dir, &[]).unwrap();
        assert!(load(&dir).unwrap().is_empty());
    }

    #[test]
    fn reject_corrupt_oversized_or_unsafe_recovery() {
        let (_home, dir) = fixture();
        let path = jobs_path(&dir).unwrap();
        let job = |id| Intent {
            id,
            scope: Scope::Library,
            paused: false,
        };
        for jobs in [
            (1..=MAX_JOBS as u64 + 1).map(job).collect(),
            vec![job(1), job(1)],
            vec![job(0)],
            vec![Intent {
                scope: Scope::System("../gb".into()),
                ..job(1)
            }],
        ] {
            fs::write(&path, serde_json::to_vec(&jobs).unwrap()).unwrap();
            assert!(load(&dir).is_err());
        }
        fs::write(&path, "[").unwrap();
        assert!(load(&dir).is_err());
        fs::write(&path, "[]".to_owned() + &" ".repeat(MAX_BYTES as usize)).unwrap();
        assert!(load(&dir).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn never_follow_redirected_state() {
        use std::os::unix::fs::symlink;
        let (home, dir) = fixture();
        let base = home.path();
        let target = base.join("target");
        fs::write(&target, "[]").unwrap();
        symlink(&target, jobs_path(&dir).unwrap()).unwrap();
        assert!(load(&dir).is_err());
        assert!(save(&dir, &[]).is_err());
        fs::remove_dir_all(&dir).unwrap();
        symlink(base, &dir).unwrap();
        assert!(save(&dir, &[]).is_err());
        let open = || directory(&base.join("ROMs"), base, &base.join("ES-DE"));
        assert!(open().is_err());
        let local = dir.parent().unwrap();
        fs::remove_dir_all(local).unwrap();
        symlink(base, local).unwrap();
        assert!(open().is_err());
    }
}
