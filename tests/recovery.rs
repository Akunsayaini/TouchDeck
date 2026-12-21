use touchdeck::output::*;

#[derive(Default)]
struct Recorder {
    guard: u64,
    log: Vec<(u64, Vec<Event>)>,
    limit: Option<usize>,
    crash: bool,
}
impl Sink for Recorder {
    fn publish(&mut self, mask: u64) {
        self.guard = mask
    }
    fn send(&mut self, events: &[Event]) -> usize {
        self.log.push((self.guard, events.to_vec()));
        if self.crash {
            panic!("simulated failure during OS insertion")
        }
        self.limit.unwrap_or(usize::MAX).min(events.len())
    }
}
fn target(held: u64) -> Target {
    Target {
        held,
        ..Default::default()
    }
}
fn switch(bit: u64, down: bool) -> Event {
    Event::Switch { bit, down }
}

#[test]
fn edges_only_one_batch_and_disarm_releases_all() {
    let (mut l, mut s) = (Ledger::default(), Recorder::default());
    assert!(l.apply(target(LEFT), &mut s));
    for _ in 0..200 {
        assert!(l.apply(target(LEFT), &mut s))
    }
    assert_eq!(s.log.len(), 1);
    assert!(l.apply(
        Target {
            held: LEFT | RIGHT,
            dx: 3,
            dy: 8,
            wheel: 0
        },
        &mut s
    ));
    assert_eq!(
        s.log[1],
        (LEFT | RIGHT, vec![switch(RIGHT, true), Event::Move(3, 8)])
    );
    assert!(l.apply(target(0), &mut s));
    assert_eq!(
        s.log[2],
        (
            LEFT | RIGHT,
            vec![switch(LEFT, false), switch(RIGHT, false)]
        )
    );
    assert_eq!((s.guard, l.held()), (0, 0));
    assert!(l.apply(target(0), &mut s));
    assert_eq!(s.log.len(), 3);
}
#[test]
fn partial_send_retains_union_then_cleanup_only_sends_ups() {
    let (mut l, mut s) = (Ledger::default(), Recorder::default());
    l.apply(target(LEFT), &mut s);
    s.limit = Some(1);
    assert!(!l.apply(target(RIGHT | SHIFT), &mut s));
    assert_eq!(s.guard, LEFT | RIGHT | SHIFT);
    assert!(!l.apply(target(0), &mut s));
    assert_eq!(l.held(), LEFT | RIGHT | SHIFT);
    s.limit = None;
    assert!(l.apply(target(0), &mut s));
    assert!(s
        .log
        .last()
        .unwrap()
        .1
        .iter()
        .all(|e| matches!(e, Event::Switch { down: false, .. })));
    assert_eq!(s.guard, 0);
}
#[test]
fn zero_insertions_do_not_invent_ownership_or_forget_failed_ups() {
    let (mut l, mut s) = (Ledger::default(), Recorder::default());
    s.limit = Some(0);
    assert!(!l.apply(target(LEFT), &mut s));
    assert_eq!(s.guard, 0);
    s.limit = None;
    assert!(l.apply(target(RIGHT), &mut s));
    s.limit = Some(0);
    assert!(!l.apply(target(0), &mut s));
    assert_eq!(s.guard, RIGHT);
    assert_eq!(l.held(), RIGHT);
}
#[test]
fn abort_window_is_covered_before_os_call_returns() {
    let (mut l, mut s) = (Ledger::default(), Recorder::default());
    l.apply(target(LEFT), &mut s);
    s.crash = true;
    assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(
        || l.apply(target(RIGHT | CTRL), &mut s)
    ))
    .is_err());
    assert_eq!(s.guard, LEFT | RIGHT | CTRL);
    let mut events = vec![];
    plan(s.guard, Target::default(), &mut events);
    assert_eq!(
        events,
        vec![
            switch(LEFT, false),
            switch(RIGHT, false),
            switch(CTRL, false)
        ]
    );
}
#[test]
fn modifiers_bracket_regular_buttons_and_wheel() {
    let mut v = vec![];
    plan(
        LEFT | SHIFT,
        Target {
            held: CTRL | MIDDLE,
            dx: 0,
            dy: 0,
            wheel: -1,
        },
        &mut v,
    );
    assert_eq!(
        v,
        vec![
            switch(LEFT, false),
            switch(SHIFT, false),
            switch(CTRL, true),
            switch(MIDDLE, true),
            Event::Wheel(-1)
        ]
    );
}
#[test]
fn key_bits_are_unique_and_contiguous() {
    let mut mask = LEFT | RIGHT | MIDDLE | SHIFT | CTRL;
    for k in "abcdefghijklmnopqrstuvwxyz0123456789".chars() {
        let bit = button(&k.to_string()).unwrap();
        assert_eq!(mask & bit, 0);
        mask |= bit;
    }
    assert_eq!(mask | button("space").unwrap(), VALID);
    assert_eq!(bits(VALID).count(), 42);
}
#[test]
fn all_short_batches_preserve_every_possibly_held_bit() {
    for old in 0..16 {
        for new in 0..16 {
            let mut events = vec![];
            plan(old, target(new), &mut events);
            for count in 0..=events.len() {
                let (mut l, mut s) = (Ledger::default(), Recorder::default());
                l.apply(target(old), &mut s);
                s.limit = Some(count);
                assert_eq!(l.apply(target(new), &mut s), count == events.len());
                let mut actual = old;
                for e in events.iter().take(count) {
                    if let Event::Switch { bit, down } = e {
                        if *down {
                            actual |= bit
                        } else {
                            actual &= !bit
                        }
                    }
                }
                assert_eq!(actual & !s.guard, 0);
                assert_eq!(l.held(), s.guard);
                s.limit = None;
                assert!(l.apply(target(0), &mut s));
                assert_eq!(s.guard, 0);
            }
        }
    }
}
