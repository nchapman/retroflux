//! Test a timing shortcut separately from gameplay, where compensating errors
//! can hide an incorrect charge. Keep this harness in dev-dependencies only.

/// First input outside the declared absolute error in guest ticks.
#[derive(Debug, PartialEq, Eq)]
pub struct Difference<T> {
    /// Zero-based index in the input sequence.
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
/// Each trial calls `input`, `exact` and `fast` once, in that order. For a
/// stateful charge, start the two models in the same state but let each advance
/// independently. Here a read on the same 256-byte page costs one tick, not four.
///
/// ```
/// use retroflux_test_host::cost::check;
/// let mut page = None;
/// let mut last_address = None;
/// check(1000, 0, |bits| bits % 4096,
///     |&address| {
///         let next = address / 256;
///         if page.replace(next) == Some(next) { 1 } else { 4 }
///     },
///     |&address| {
///         let previous = last_address.replace(address);
///         if previous.is_some_and(|old| (old ^ address) < 256) { 1 } else { 4 }
///     },
/// ).unwrap();
/// ```
///
/// To reproduce a failure, reset all three callbacks to their original state
/// and run `difference.trial + 1` trials with the same tolerance. The random
/// sequence restarts on each call. The last operand alone may not reproduce
/// the charge.
///
/// # Panics
/// Panics if no trials were requested.
pub fn check<T>(
    trials: u32,
    tolerance: u64,
    mut input: impl FnMut(u64) -> T,
    mut exact: impl FnMut(&T) -> u64,
    mut fast: impl FnMut(&T) -> u64,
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
fn a_free_page_hit_is_caught_only_after_the_page_is_open() {
    fn read(hit_cost: u64) -> impl FnMut(&u64) -> u64 {
        let mut open = None;
        move |&page| {
            if open.replace(page) == Some(page) {
                hit_cost
            } else {
                4
            }
        }
    }
    let run = |trials| {
        let mut pages = [2, 3, 2, 2, 3].into_iter();
        check(trials, 0, |_| pages.next().unwrap(), read(1), read(0))
    };
    run(3).unwrap();
    let failure = run(5).unwrap_err();
    assert_eq!(
        failure,
        Difference {
            trial: 3,
            input: 2,
            exact: 1,
            fast: 0
        }
    );
    assert_eq!(run(failure.trial + 1), Err(failure));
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
