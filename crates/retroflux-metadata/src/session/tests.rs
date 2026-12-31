use super::*;
use retroflux_library::System;

#[test]
fn completed_foreground_work_precedes_bulk_storage_but_never_crosses_a_control() {
    let now = Instant::now();
    let mut queue = Queue::default();
    let system = Arc::new(System::new("gb".into(), "data".into()));
    let selected = Game::new("selected".into(), system.clone());
    let other = Game::new("other".into(), system);
    queue.viewport(vec![selected.clone(), other.clone()], now);
    let bulk = || Event::Identified(vec!["bulk".into()], Ok(vec![None]));
    let art = || Event::Fetched(0, selected.path.clone(), String::new(), Ok(vec![1]));
    let other = Event::Identified(vec![other.path], Ok(vec![None]));
    let mut events = VecDeque::from([other, art()]);
    assert!(matches!(
        next_event(&mut events, &queue, now),
        Event::Fetched(..)
    ));
    assert!(matches!(
        next_event(&mut events, &queue, now),
        Event::Identified(..)
    ));
    let mut events = VecDeque::from([
        bulk(),
        Event::Command(Command::Cancel(1), mpsc::channel().0),
        art(),
    ]);
    assert!(matches!(
        next_event(&mut events, &queue, now),
        Event::Identified(..)
    ));
    assert!(matches!(
        next_event(&mut events, &queue, now),
        Event::Command(..)
    ));
    assert!(matches!(
        next_event(&mut events, &queue, now),
        Event::Fetched(..)
    ));
}
