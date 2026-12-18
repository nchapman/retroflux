use retroflux_time::{
    Converter, EmulatedClock, FixedClock, PhaseChange, Rate, Replay, ReplayError, Rounding,
    SeededBytes, Ticks, TimeError, UnixNanos, WallClock,
};

#[derive(Debug, PartialEq, Eq)]
enum Master {}
#[derive(Debug, PartialEq, Eq)]
enum Device {}

#[test]
fn target_rate_change_preserves_phase_not_duration() {
    let source = Rate::<Master>::hz(100).unwrap();
    let mut c = Converter::new(source, Rate::<Device>::hz(10).unwrap());
    c.advance(Ticks::new(1)).unwrap();
    assert_eq!(c.phase(), (1, 10));
    c.change_rates(source, Rate::hz(5).unwrap(), PhaseChange::PreserveExact)
        .unwrap();
    assert_eq!(c.phase(), (2, 20));
    assert_eq!(c.advance(Ticks::new(18)).unwrap().count(), 1);
}

#[test]
fn rates_and_one_shot_rounding() {
    assert_eq!(Rate::<Master>::hz(0), Err(TimeError::InvalidRate));
    assert_eq!(Rate::<Master>::new(1, 0), Err(TimeError::InvalidRate));
    let source = Rate::<Master>::new(120_000, 2002).unwrap();
    assert_eq!(source.ratio(), (60_000, 1001));
    let mut c = Converter::new(source, Rate::<Device>::hz(48_000).unwrap());
    let one = Ticks::new(1);
    assert_eq!(c.advance(one).unwrap().count(), 800);
    assert_eq!(c.convert(one, Rounding::Exact), Err(TimeError::Inexact));
    assert_eq!(c.convert(one, Rounding::Floor).unwrap().count(), 800);
    assert_eq!(c.convert(one, Rounding::Ceil).unwrap().count(), 801);
    for mode in [Rounding::Exact, Rounding::Floor, Rounding::Ceil] {
        assert_eq!(c.convert(Ticks::new(5), mode).unwrap().count(), 4004);
    }
    assert_eq!(c.phase(), (4, 5));
}

#[test]
fn uneven_chunks_match_whole_interval_and_independent_consumers() {
    let master = Rate::<Master>::hz(10_000_000).unwrap();
    let mut audio = Converter::new(master, Rate::<Device>::hz(48_000).unwrap());
    let mut reference = audio.clone();
    let mut elapsed = 0;
    let mut total = 0;
    for chunk in [1, 1000, 0, 103, 97, 2181].into_iter().cycle().take(10_000) {
        elapsed += chunk;
        total += audio.advance(Ticks::new(chunk)).unwrap().count();
    }
    assert_eq!(reference.phase().0, 0);
    assert_eq!(
        total,
        reference.advance(Ticks::new(elapsed)).unwrap().count()
    );
    assert_eq!(audio.phase(), reference.phase());
}

#[test]
fn rate_changes_never_silently_round_phase() {
    let target = Rate::<Device>::hz(1).unwrap();
    let mut c = Converter::new(Rate::<Master>::hz(2).unwrap(), target);
    c.advance(Ticks::new(1)).unwrap();
    let three = Rate::hz(3).unwrap();
    assert_eq!(
        c.change_rates(three, target, PhaseChange::PreserveExact),
        Err(TimeError::Inexact)
    );
    assert_eq!(c.rates().0.ratio(), (2, 1));
    assert_eq!(c.phase(), (1, 2));
    c.change_rates(
        Rate::hz(8).unwrap(),
        Rate::hz(2).unwrap(),
        PhaseChange::PreserveExact,
    )
    .unwrap();
    assert_eq!(c.phase(), (2, 4));
    assert_eq!(c.advance(Ticks::new(3)).unwrap().count(), 1);
    c.change_rates(three, target, PhaseChange::Reset).unwrap();
    assert_eq!(c.phase(), (0, 3));
}

#[test]
fn extremes_and_overflow_are_checked_before_state_changes() {
    let fast = Rate::<Master>::hz(u32::MAX).unwrap();
    let slow = Rate::<Device>::new(1, u32::MAX).unwrap();
    let max = Ticks::new(u64::MAX);
    let c = Converter::new(fast, slow);
    assert_eq!(c.convert(max, Rounding::Ceil).unwrap().count(), 2);
    let mut reverse = Converter::new(slow, fast);
    assert_eq!(
        reverse.advance(Ticks::new(u64::MAX)),
        Err(TimeError::Overflow)
    );
    let mut c = Converter::new(
        Rate::<Master>::hz(2).unwrap(),
        Rate::<Device>::hz(3).unwrap(),
    );
    c.advance(Ticks::new(1)).unwrap();
    assert_eq!(c.advance(max), Err(TimeError::Overflow));
    assert_eq!(c.phase(), (1, 2));
    assert_eq!(c.advance(Ticks::new(1)).unwrap().count(), 2);
}

#[test]
fn deterministic_wall_time_only_moves_on_advance() {
    let fixed = FixedClock(UnixNanos(-100));
    let mut clock = EmulatedClock::new(fixed.now(), Rate::<Master>::hz(3).unwrap());
    clock.advance(Ticks::new(1)).unwrap();
    assert_eq!(clock.now(), UnixNanos(333_333_233));
    clock
        .change_rate(Rate::hz(6).unwrap(), PhaseChange::PreserveExact)
        .unwrap();
    clock.advance(Ticks::new(4)).unwrap();
    assert_eq!(clock.now(), UnixNanos(999_999_900));
    assert_eq!(fixed.now(), UnixNanos(-100));
    let mut limit = EmulatedClock::new(
        UnixNanos(i128::MAX),
        Rate::<Master>::hz(2_000_000_000).unwrap(),
    );
    assert_eq!(limit.advance(Ticks::new(3)), Err(TimeError::Overflow));
    limit.advance(Ticks::new(1)).unwrap();
    assert_eq!(limit.now(), UnixNanos(i128::MAX));
}

#[test]
fn seeded_stream_has_stable_order_and_retains_partial_words() {
    let mut expected = [0; 16];
    SeededBytes::new(0).fill(&mut expected);
    assert_eq!(expected[..8], 0xe220a8397b1dcdaf_u64.to_le_bytes());
    assert_eq!(expected[8..], 0x6e789e6aa1b965f4_u64.to_le_bytes());
    let mut stream = SeededBytes::new(0);
    let mut actual = [0; 16];
    for chunk in actual.chunks_mut(3) {
        stream.fill(&mut []);
        stream.fill(chunk);
    }
    assert_eq!(actual, expected);
}

#[test]
fn strict_replay_checks_order_underread_and_overread() {
    let samples = [((1, "a"), 3), ((1, "a"), 5), ((1, "b"), 7)];
    let mut replay = Replay::new(&samples);
    for (key, value) in &samples {
        assert_eq!(replay.read(key), Ok(value));
    }
    replay.finish().unwrap();
    let mut short = Replay::new(&samples);
    short.read(&(1, "a")).unwrap();
    assert_eq!(
        short.finish(),
        Err(ReplayError::Unused {
            index: 1,
            remaining: 2
        })
    );
    let mut wrong = Replay::new(&samples);
    let mismatch = ReplayError::Mismatch { index: 0 };
    assert_eq!(wrong.read(&(1, "b")), Err(mismatch));
    assert_eq!(wrong.read(&(1, "a")), Err(mismatch));
    assert_eq!(wrong.finish(), Err(mismatch));
    let mut empty = Replay::new(&samples[..0]);
    assert_eq!(
        empty.read(&(1, "a")),
        Err(ReplayError::Exhausted { index: 0 })
    );
    assert!(empty.finish().is_err());
}
