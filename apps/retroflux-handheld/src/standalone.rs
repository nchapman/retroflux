//! Boot shell handoff. The shell owns persistence; this process sees only
//! one private temporary directory and never opens a path from a marker.
use std::fs;
use std::io::{self, Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use retroflux_frontend::{AppResult, Application, playback::Game};

const LIMIT: u64 = 1024;

pub fn directory(supervised: bool) -> Option<PathBuf> {
    if !supervised || std::env::var("RETROFLUX_STANDALONE").as_deref() != Ok("1") {
        return None;
    }
    std::env::var_os("TMPDIR")
        .map(PathBuf::from)
        .filter(|dir| dir.is_absolute())
}

pub fn prepare(dir: &Path) -> io::Result<Option<Vec<u8>>> {
    // Never let a prior process authorize resume on a library or failed exit.
    match fs::remove_file(dir.join("resume.next")) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
        _ => (),
    }
    Ok(consume(dir))
}

fn consume(dir: &Path) -> Option<Vec<u8>> {
    let path = dir.join("resume");
    let file = fs::File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(&path)
        .ok()?;
    fs::remove_file(path).ok()?;
    let mut bytes = Vec::new();
    if file.metadata().ok()?.is_file() {
        file.take(LIMIT + 1).read_to_end(&mut bytes).ok()?;
    }
    (1..=LIMIT).contains(&(bytes.len() as u64)).then_some(bytes)
}

pub fn shutdown(
    dir: Option<&Path>,
    app: &mut Application<Game>,
    result: AppResult<()>,
) -> AppResult<()> {
    let Some(dir) = dir else {
        return app.shutdown(result);
    };
    if let Some(marker) = app.shutdown_with_resume(result)? {
        publish(dir, &marker)?;
        eprintln!("Standalone: resume.next ready");
    }
    Ok(())
}

fn publish(dir: &Path, marker: &str) -> io::Result<()> {
    let mut temp = tempfile::NamedTempFile::new_in(dir)?;
    temp.write_all(marker.as_bytes())?;
    temp.persist(dir.join("resume.next"))?;
    Ok(())
}

#[test]
fn consumes_once_and_never_follows_links_or_accepts_oversize_hints() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let path = root.join("resume");
    publish(root, "hint").unwrap();
    std::os::unix::fs::symlink(root.join("resume.next"), &path).unwrap();
    assert!(consume(root).is_none());
    fs::rename(root.join("resume.next"), &path).unwrap();
    assert_eq!(consume(root).unwrap(), b"hint");
    assert!(consume(root).is_none());
    for n in [0, 1024, 1025] {
        fs::write(&path, vec![1; n]).unwrap();
        assert_eq!(consume(root).is_some(), n == 1024);
        assert!(!path.exists());
    }
}

#[test]
fn no_output_survives_a_library_or_failed_exit() {
    use retroflux_frontend::{Platform, menu::Menu};
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    for failed in [false, true] {
        publish(root, "old").unwrap();
        assert!(prepare(root).unwrap().is_none());
        let mut app = Application::new(Platform::Handheld, Menu::default());
        let result = if failed {
            Err("host error".into())
        } else {
            Ok(())
        };
        assert_eq!(shutdown(Some(root), &mut app, result).is_err(), failed);
        assert!(!root.join("resume.next").exists());
    }
}
