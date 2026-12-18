use retroflux_signal::{Integrator, Progress};

#[test]
fn fractional_edges_and_signed_rounding() {
    // Five units per bin, two per tick. First bin: 2*10 + 3*(-2).
    let mut signal = Integrator::new(5, 2, [10, -10]).unwrap();
    assert!(signal.transition(1, [-2, 2], &mut []).unwrap().complete);
    let mut out = [[99; 2]; 3];
    let progress = signal.transition(5, [3, 4], &mut out).unwrap();
    assert_eq!(
        progress,
        Progress {
            written: 2,
            complete: true
        }
    );
    assert_eq!(out, [[2, -2], [-2, 2], [99, 99]]);
    assert!(signal.transition(5, [7, 8], &mut []).unwrap().complete);
    assert!(signal.transition(8, [0; 2], &mut out).unwrap().complete);
    assert_eq!(out[0], [7, 8]);
    assert_eq!(signal.state().area, [7, 8]);
}

#[test]
fn uneven_chunks_and_partial_bin_restore_match_one_pass() {
    let mut signal = Integrator::new(1_000_003, 44_100, [5, -27]).unwrap();
    assert!(signal.transition(7, [-9, 20], &mut []).unwrap().complete);
    let mut whole = signal.clone();
    let mut expected = vec![[0; 2]; 44_100];
    let end = 1_000_003;
    let progress = whole.transition(end, [0; 2], &mut expected).unwrap();
    assert!(progress.complete);
    assert_eq!(progress.written, expected.len());
    assert_eq!(whole.state().area, [0; 2]);

    let mut actual = Vec::new();
    for tick in [11, 87, 99, 500_107, end] {
        signal = Integrator::restore(signal.state()).unwrap();
        let level = if tick == end { [0; 2] } else { [-9, 20] };
        loop {
            let mut buf = [[0; 2]; 31];
            let progress = signal.transition(tick, level, &mut buf).unwrap();
            actual.extend_from_slice(&buf[..progress.written]);
            if progress.complete {
                break;
            }
            assert_eq!(progress.written, buf.len());
        }
    }
    assert_eq!(actual, expected);
    assert_eq!(signal.state(), whole.state());
}

#[test]
fn backpressure_can_pause_inside_a_tick() {
    let mut signal = Integrator::new(2, 5, [4, 9]).unwrap();
    let mut out = [[0; 2]];
    assert!(!signal.transition(1, [0; 2], &mut []).unwrap().complete);
    assert!(!signal.transition(1, [0; 2], &mut out).unwrap().complete);
    assert_eq!(out, [[4, 9]]);
    let mut signal = Integrator::restore(signal.state()).unwrap();
    assert_eq!(signal.state().level, [4, 9]);
    assert!(signal.transition(1, [0; 2], &mut out).unwrap().complete);
    assert_eq!(out, [[4, 9]]);
    assert_eq!(signal.state().area, [4, 9]);
    assert_eq!(signal.state().level, [0; 2]);
}

#[test]
fn maximum_values_are_bounded_by_output_capacity() {
    let extremes = [i32::MIN, i32::MAX];
    let mut signal = Integrator::new(u32::MAX, u32::MAX, extremes).unwrap();
    let mut out = [[0; 2]; 2];
    let progress = signal.transition(u64::MAX, [0; 2], &mut out).unwrap();
    assert!(!progress.complete);
    assert_eq!(progress.written, 2);
    assert_eq!(out, [extremes; 2]);
    let mut state = signal.state();
    state.position = u128::from(u64::MAX - 1) * u128::from(u32::MAX);
    let mut signal = Integrator::restore(state).unwrap();
    assert!(
        signal
            .transition(u64::MAX, [0; 2], &mut out)
            .unwrap()
            .complete
    );
}

#[test]
fn invalid_rates_states_and_backwards_events_are_rejected() {
    assert!(Integrator::new(0, 1, [0; 2]).is_err());
    assert!(Integrator::new(1, 0, [0; 2]).is_err());
    let mut signal = Integrator::new(3, 1, [1, 2]).unwrap();
    assert!(signal.transition(1, [0; 2], &mut []).unwrap().complete);
    let mut out = [[42; 2]];
    let mut state = signal.state();
    assert!(signal.transition(0, [3; 2], &mut out).is_err());
    assert_eq!(signal.state(), state);
    assert_eq!(out, [[42; 2]]);
    state.area[1] = i64::from(i32::MIN) - 1;
    assert!(Integrator::restore(state).is_err());
    state.area = [0; 2];
    state.position = u128::MAX;
    assert!(Integrator::restore(state).is_err());
}
