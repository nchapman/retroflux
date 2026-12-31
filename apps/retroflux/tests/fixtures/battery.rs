use std::process::Output;

// Only the diagnostic's first pre-mutation observation matters. Never dump
// subprocess output, storage paths or file contents in a failure report.
pub fn check(phase: &str, output: Output, code: i32, expected: &str) {
    assert_eq!(output.status.code(), Some(code), "{phase}: process exit");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let first = stdout.lines().find_map(|line| line.strip_prefix("guest "));
    assert!(
        first == Some(expected),
        "{phase}: guest-visible machine/RAM/RTC mismatch"
    );
}
