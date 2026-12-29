//! Test a timing shortcut separately from gameplay, where compensating errors
//! can hide an incorrect charge. Keep this harness in dev-dependencies only.

/// First input outside the declared absolute error in guest ticks.
#[derive(Debug, PartialEq, Eq)]
pub struct Difference<T> {
    pub trial: u32,
    pub input: T,
    pub exact: u64,
    pub fast: u64,
}

/// Map deterministic random words to valid operations. Call the real exact and
/// fast cost functions on the same operand. Use zero tolerance for fixed charges.
///
/// ```
/// use retroflux_test_host::cost::check;
/// check(10_000, 0, |bits| bits % 4096, |&n| n * 2 + 3, |&n| (n << 1) + 3).unwrap();
/// ```
///
/// # Panics
/// Panics if no trials were requested.
pub fn check<T>(
    trials: u32,
    tolerance: u64,
    input: impl Fn(u64) -> T,
    exact: impl Fn(&T) -> u64,
    fast: impl Fn(&T) -> u64,
) -> Result<(), Difference<T>> {
    assert!(trials > 0, "cost check needs at least one trial");
    let mut bits = 0x9e37_79b9_7f4a_7c15_u64;
    for trial in 0..trials {
        bits ^= bits << 13;
        bits ^= bits >> 7;
        bits ^= bits << 17;
        let input = input(bits);
        let exact = exact(&input);
        let fast = fast(&input);
        if exact.abs_diff(fast) > tolerance {
            return Err(Difference {
                trial,
                input,
                exact,
                fast,
            });
        }
    }
    Ok(())
}

#[test]
fn a_free_palette_load_fails_even_if_the_other_operations_agree() {
    let op = |bits: u64| (bits % 16, (bits >> 8) % 1024);
    let exact = |&(code, pixels): &(u64, u64)| if code == 7 { 12 } else { 3 + pixels };
    let faulty = |operand: &(u64, u64)| if operand.0 == 7 { 0 } else { exact(operand) };
    check(1000, 0, op, exact, exact).unwrap();
    check(1000, 1, op, exact, |operand| exact(operand) + 1).unwrap();
    let failure = check(1000, 0, op, exact, faulty).unwrap_err();
    assert_eq!((failure.input.0, failure.exact, failure.fast), (7, 12, 0));
}
