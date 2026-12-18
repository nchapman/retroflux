//! Run a trusted trace adapter without exposing its output to Lab's JSON stream.
use std::fs::File;
use std::io::ErrorKind::{Interrupted, TimedOut, WouldBlock};
use std::io::{Read, Seek, Write};
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::AppResult;

pub(super) fn capture(executable: &Path, request: &Value, max_bytes: u64) -> AppResult<File> {
    capture_with_timeout(executable, request, max_bytes, Duration::from_secs(60))
}

fn capture_with_timeout(
    executable: &Path,
    request: &Value,
    max_bytes: u64,
    timeout: Duration,
) -> AppResult<File> {
    const POLL: Duration = Duration::from_millis(10);

    let mut input = tempfile::tempfile()?;
    serde_json::to_writer(&mut input, request)?;
    input.rewind()?;
    let mut output = tempfile::tempfile()?;
    // A socket gives reads a timeout even if a descendant inherits stdout.
    let (mut stdout, remote) = UnixStream::pair()?;
    stdout.set_read_timeout(Some(POLL))?;
    let mut child = Command::new(executable.canonicalize()?)
        .stdin(input)
        .stdout(OwnedFd::from(remote))
        .stderr(Stdio::null())
        .spawn()?;
    let start = Instant::now();
    let result = (|| -> AppResult<File> {
        let mut buffer = [0; 64 * 1024];
        let mut written = 0;
        let mut eof = false;
        loop {
            if start.elapsed() >= timeout {
                return Err(format!("trace adapter timed out after {timeout:?}").into());
            }
            if let Some(status) = child.try_wait()? {
                if !status.success() {
                    return Err(format!("trace adapter: {status}").into());
                }
                if eof {
                    if written == 0 {
                        return Err("trace adapter produced empty output".into());
                    }
                    output.rewind()?;
                    return Ok(output);
                }
            }
            // EOF and process exit can arrive in either order.
            if eof {
                std::thread::sleep(POLL);
                continue;
            }
            match stdout.read(&mut buffer) {
                Ok(0) => eof = true,
                Ok(n) => {
                    if n as u64 > max_bytes - written {
                        return Err(format!("trace adapter exceeded {max_bytes} bytes").into());
                    }
                    output.write_all(&buffer[..n])?;
                    written += n as u64;
                }
                Err(e) if matches!(e.kind(), WouldBlock | TimedOut | Interrupted) => {}
                Err(e) => return Err(e.into()),
            }
        }
    })();
    if result.is_err() {
        let _ = child.kill();
        let _ = child.wait();
    }
    result
}

#[cfg(test)]
mod tests {
    use std::fs::{self, Permissions};
    use std::os::unix::fs::PermissionsExt;

    use serde_json::json;
    use tempfile::tempdir;

    use super::*;

    fn script(dir: &Path, body: &str) -> AppResult<std::path::PathBuf> {
        let path = dir.join("test adapter");
        fs::write(&path, format!("#!/bin/sh\n{body}\n"))?;
        fs::set_permissions(&path, Permissions::from_mode(0o700))?;
        Ok(path)
    }

    #[test]
    fn captures_binary_stdout_at_limit_and_rewinds() -> AppResult<()> {
        let dir = tempdir()?;
        let path = script(
            dir.path(),
            r#"
            test "$#" = 0 || exit 1
            echo diagnostic >&2
            printf '\000\377'
            cat
        "#,
        )?;
        let request = json!({"input": "x".repeat(256 * 1024)});
        let mut expected = vec![0, 255];
        serde_json::to_writer(&mut expected, &request)?;
        let mut file = capture(&path, &request, expected.len() as u64)?;
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)?;
        assert_eq!(bytes, expected);
        Ok(())
    }

    #[test]
    fn rejects_empty_failed_and_over_budget_output() -> AppResult<()> {
        let dir = tempdir()?;
        for (body, reason) in [
            ("exit 0", "empty"),
            ("printf x; exit 7", "exit status: 7"),
            ("printf abcd; exec sleep 5", "exceeded"),
        ] {
            let path = script(dir.path(), body)?;
            let error =
                capture_with_timeout(&path, &Value::Null, 3, Duration::from_secs(1)).unwrap_err();
            assert!(error.to_string().contains(reason), "{error}");
        }
        Ok(())
    }

    #[test]
    fn deadline_covers_silent_child_closed_stdout_and_inherited_stdout() -> AppResult<()> {
        let dir = tempdir()?;
        for body in [
            "exec sleep 2",
            "printf x; exec >&-; exec sleep 2",
            "printf x; sleep 2 & exit 0",
        ] {
            let path = script(dir.path(), body)?;
            let start = Instant::now();
            let error = capture_with_timeout(&path, &Value::Null, 1, Duration::from_millis(100))
                .unwrap_err();
            assert!(error.to_string().contains("timed out"), "{error}");
            assert!(start.elapsed() < Duration::from_secs(1));
        }
        Ok(())
    }
}
