use touchdeck::{
    config::{Action, Config, TEMPLATE},
    engine::{Engine, Gate},
    hid::{Contact, Frame, Size},
    output::{button, Target, CTRL, LEFT, MIDDLE, RIGHT, SHIFT},
};
const PAD: Size = Size {
    width: 100.,
    height: 50.,
};
fn tip(id: u32, x: f64, y: f64) -> Contact {
    Contact {
        id,
        x,
        y,
        tip: true,
        confidence: true,
    }
}
fn frame(points: &[Contact]) -> Frame {
    let mut f = Frame {
        len: points.len(),
        ..Default::default()
    };
    f.contacts[..points.len()].copy_from_slice(points);
    f
}
fn feed(e: &mut Engine, points: &[Contact], time: u64) -> Target {
    e.update(&frame(points), PAD, time)
}
fn engine(settings: &str) -> Engine {
    Engine::new(Config::parse(settings).unwrap())
}
fn dxdy(target: Target) -> (i32, i32) {
    (target.dx, target.dy)
}

#[test]
fn fire_aim_scope_release_in_both_orders() {
    let mut e = engine("speed=10");
    let l = tip(0, 0.15, 0.3);
    let r = tip(75, 0.7, 0.7);
    let r2 = tip(7, 0.9, 0.3);
    assert_eq!(feed(&mut e, &[l], 0).held, LEFT);
    assert_eq!(
        feed(&mut e, &[l, r], 10),
        Target {
            held: LEFT,
            ..Default::default()
        }
    );
    let moved = tip(75, 0.72, 0.74);
    assert_eq!(
        feed(&mut e, &[r2, l, moved], 20),
        Target {
            held: LEFT | RIGHT,
            dx: 20,
            dy: 20,
            wheel: 0
        }
    );
    assert_eq!(feed(&mut e, &[moved, r2], 30).held, RIGHT);
    assert_eq!(feed(&mut e, &[moved, r2, l], 40).held, LEFT | RIGHT);
    assert_eq!(feed(&mut e, &[moved, l], 50).held, LEFT);
    assert_eq!(feed(&mut e, &[], 60), Target::default());
}
#[test]
fn two_right_then_lift_primary_never_teleports() {
    let mut e = engine("");
    let r = tip(1, 0.6, 0.65);
    let r2 = tip(2, 0.89, 0.1);
    assert_eq!(feed(&mut e, &[r2, r], 0).held, RIGHT);
    assert_eq!(dxdy(feed(&mut e, &[r, tip(2, 0.8, 0.8)], 8)), (0, 0));
    assert_eq!(feed(&mut e, &[r2], 16), Target::default());
    assert_eq!(dxdy(feed(&mut e, &[tip(2, 0.90, 0.10)], 24)), (12, 0));
}
#[test]
fn crossing_split_and_extra_zone_is_sticky_until_lift() {
    let mut e = engine("zone=0,0,100,10,middle");
    let a = tip(1, 0.48, 0.4);
    let b = tip(2, 0.51, 0.4);
    feed(&mut e, &[a, b], 0);
    let out = feed(&mut e, &[tip(2, 0.45, 0.4), tip(1, 0.55, 0.05)], 10);
    assert_eq!((out.held, out.dx), (LEFT, -72));
    feed(&mut e, &[], 20);
    assert_eq!(feed(&mut e, &[tip(1, 0.55, 0.05)], 30).held, MIDDLE);
}
#[test]
fn palm_quarantine_including_confidence_loss() {
    let mut e = engine("");
    let l = tip(8, 0.25, 0.6);
    let palm = Contact {
        confidence: false,
        ..l
    };
    assert_eq!(feed(&mut e, &[palm], 0).held, 0);
    assert_eq!(feed(&mut e, &[l], 10).held, 0);
    feed(&mut e, &[], 20);
    assert_eq!(feed(&mut e, &[l], 30).held, LEFT);
    assert_eq!(feed(&mut e, &[palm], 40).held, 0);
    assert_eq!(feed(&mut e, &[l], 50).held, 0);
}
#[test]
fn palm_cannot_be_second_aim_finger() {
    let mut e = engine("");
    let p = Contact {
        confidence: false,
        ..tip(2, 0.8, 0.4)
    };
    assert_eq!(feed(&mut e, &[p, tip(0, 0.55, 0.5)], 0), Target::default());
}
#[test]
fn repeated_action_is_held_until_last_owner_lifts() {
    let mut e = engine("zone=0,0,50,50,key:w");
    let (a, b) = (tip(1, 0.1, 0.2), tip(2, 0.2, 0.2));
    assert_eq!(feed(&mut e, &[a, b], 0).held, button("w").unwrap());
    assert_eq!(feed(&mut e, &[b], 10).held, button("w").unwrap());
    assert_eq!(feed(&mut e, &[], 20).held, 0);
}
#[test]
fn tip_up_slots_never_contribute() {
    let mut e = engine("");
    let r = tip(1, 0.7, 0.2);
    let up = Contact {
        tip: false,
        ..tip(2, 0.91, 0.1)
    };
    assert_eq!(feed(&mut e, &[r, up], 0), Target::default());
}
#[test]
fn three_right_fingers_hold_until_only_one_remains() {
    let mut e = engine("");
    let (a, b, c) = (tip(1, 0.7, 0.2), tip(2, 0.8, 0.2), tip(3, 0.9, 0.2));
    assert_eq!(feed(&mut e, &[a, b, c], 0).held, RIGHT);
    assert_eq!(feed(&mut e, &[a, c], 10).held, RIGHT);
    assert_eq!(feed(&mut e, &[c], 20).held, 0);
}
#[test]
fn subpixel_sums_are_signed_and_physically_isotropic() {
    for sign in [-1., 1.] {
        let mut e = engine("speed=1");
        let mut sum = (0, 0);
        for i in 0..101 {
            let step = sign * i as f64 * 0.001;
            let r = feed(&mut e, &[tip(1, 0.75 + step, 0.5 + 2. * step)], i * 8);
            sum.0 += r.dx;
            sum.1 += r.dy;
        }
        assert_eq!(sum, ((sign * 10.) as i32, (sign * 10.) as i32));
    }
}
#[test]
fn exact_half_does_not_oscillate_or_leak_to_next_finger() {
    let mut e = engine("speed=0.5");
    let a = tip(1, 0.75, 0.25);
    let b = tip(1, 0.76, 0.25);
    feed(&mut e, &[a], 0);
    feed(&mut e, &[b], 10);
    for i in 2..30 {
        assert_eq!(dxdy(feed(&mut e, &[b], i * 10)), (0, 0))
    }
    assert_eq!(dxdy(feed(&mut e, &[tip(2, 0.55, 0.9)], 300)), (0, 0));
}
#[test]
fn large_discontinuity_rebases_then_continues() {
    let mut e = engine("");
    feed(&mut e, &[tip(1, 0.55, 0.1)], 0);
    assert_eq!(dxdy(feed(&mut e, &[tip(1, 0.93, 0.9)], 10)), (0, 0));
    assert_eq!(dxdy(feed(&mut e, &[tip(1, 0.94, 0.9)], 20)), (12, 0));
}
#[test]
fn boost_uses_scan_clock_including_rollover_and_batching() {
    let mut e = engine("speed=10\nacceleration=1\ninvert_y=true");
    let mut f = frame(&[tip(1, 0.6, 0.5)]);
    f.scan = Some(65500);
    e.update(&f, PAD, 20);
    f.contacts[0].y = 0.47;
    f.scan = Some(64);
    assert_eq!(dxdy(e.update(&f, PAD, 20)), (0, 23)); // 1.5 mm in 10 ms, 1.5x gain
    f.contacts[0].x = 0.63;
    f.scan = Some(114);
    assert_eq!(e.update(&f, PAD, 21).dx, 60);
}
#[test]
fn scoped_and_precision_gains_can_stack() {
    let mut e =
        engine("speed=16\nright_multiplier=0.5\nslow_multiplier=0.25\nzone=0,0,20,100,slow");
    let mut pts = [tip(1, 0.7, 0.3), tip(2, 0.9, 0.3), tip(3, 0.1, 0.3)];
    feed(&mut e, &pts, 0);
    pts[0].x = 0.71;
    let t = feed(&mut e, &pts, 10);
    assert_eq!((t.held, t.dx), (RIGHT, 2));
}
#[test]
fn timeout_and_reset_clear_held_state_and_aim_history() {
    let mut e = engine("timeout_ms=300");
    let a = [tip(1, 0.1, 0.25), tip(2, 0.7, 0.4)];
    feed(&mut e, &a, 0);
    assert!(!e.expired(299));
    assert!(e.expired(300));
    assert_eq!(feed(&mut e, &[tip(2, 0.8, 0.1)], 301), Target::default());
    e.reset();
    assert!(!e.expired(900));
    assert_eq!(feed(&mut e, &[tip(2, 0.2, 0.1)], 901).held, LEFT);
}
#[test]
fn toggle_during_hold_waits_for_lift_and_can_recover_from_missing_lift() {
    let mut g = Gate::default();
    g.enable(0, 500);
    assert!(g.frame(true, 10, 500));
    g.disable();
    assert!(!g.frame(true, 20, 500));
    g.enable(30, 500);
    assert!(!g.frame(true, 40, 500));
    assert!(g.frame(false, 50, 500));
    assert!(g.frame(true, 60, 500));
    g.disable();
    g.enable(70, 500);
    assert!(g.frame(true, 600, 500));
}
#[test]
fn wheel_is_one_detent_per_new_contact() {
    let mut e = engine("zone=0,0,20,50,wheel_up\nzone=0,50,20,100,wheel_down");
    let a = tip(1, 0.1, 0.25);
    let b = tip(2, 0.1, 0.75);
    assert_eq!(feed(&mut e, &[a], 0).wheel, 1);
    assert_eq!(feed(&mut e, &[a], 8).wheel, 0);
    assert_eq!(feed(&mut e, &[a, b], 16).wheel, -1);
    feed(&mut e, &[], 24);
    assert_eq!(feed(&mut e, &[b], 32).wheel, -1);
}
#[test]
fn template_boundaries_and_override_precedence() {
    let c = Config::parse(TEMPLATE).unwrap();
    assert_eq!(c.action(0.5, 0.), Action::Aim);
    assert_eq!(c.action(0.499, 1.), Action::Hold(LEFT));
    let c = Config::parse(
        "\u{feff}split=30\r\nzone=0,0,100,10,key:ctrl # top\nzone=50,0,100,100,key:shift",
    )
    .unwrap();
    assert_eq!(c.action(1., 0.), Action::Hold(CTRL));
    assert_eq!(c.action(1., 1.), Action::Hold(SHIFT));
    assert_eq!(c.action(0.35, 0.6), Action::Aim);
    assert_eq!(button("space"), Some(1 << 39));
}
#[test]
fn bad_configs_never_arm() {
    for bad in [
        "speed=NaN",
        "split=0",
        "timeout_ms=-1",
        "unknown=false",
        "invert_y=1",
        "zone=1,2,1,4,aim",
        "zone=1,2,3,4,key:F8",
        "zone=0,0,101,50,slow",
        "zone=0,0,50,50",
        "speed=1\nspeed=1",
        "height_mm=3",
        "acceleration=inf",
        "device=-1",
    ] {
        assert!(Config::parse(bad).is_err(), "{bad}");
    }
}
#[test]
fn randomized_contact_order_and_lifetimes_preserve_chords() {
    let mut e = engine("");
    let mut rng = 117u32;
    let mut draw = || {
        rng = rng.wrapping_mul(1664525).wrapping_add(1013904223);
        rng
    };
    let mut original = [None; 5];
    for t in 0..20_000 {
        let mut points = vec![];
        let mut nright = 0;
        let mut held = 0;
        for (id, orig) in original.iter_mut().enumerate() {
            if draw() % 5 == 0 {
                *orig = None;
                continue;
            }
            let x = (draw() % 999) as f64 / 1000.;
            let left = *orig.get_or_insert(x < 0.5);
            if left {
                held |= LEFT
            } else {
                nright += 1
            }
            points.push(tip(id as u32, x, 0.5));
        }
        if nright >= 2 {
            held |= RIGHT
        }
        if draw() % 2 == 0 {
            points.reverse()
        }
        assert_eq!(feed(&mut e, &points, t * 8).held, held, "frame {t}");
    }
}

#[test]
fn manual_recovery_covers_only_mouse_and_configured_keys() {
    let cfg =
        Config::parse("zone=0,0,20,20,key:r\nzone=20,0,40,20,key:ctrl\nzone=40,0,60,20,wheel_up")
            .unwrap();
    assert_eq!(
        cfg.recovery_mask(),
        LEFT | MIDDLE | RIGHT | CTRL | button("r").unwrap()
    );
}
