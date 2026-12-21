use touchdeck::{
    config::Config,
    engine::Engine,
    hid::*,
    output::{LEFT, RIGHT},
};
fn sample(id: u32) -> Contact {
    Contact {
        id,
        x: if id == 0 { 0.1 } else { 0.7 },
        y: 0.5,
        confidence: true,
        tip: true,
    }
}
fn packet(count: usize, scan: u16, ids: &[u32]) -> Packet {
    let mut p = Packet {
        count,
        scan: Some(scan),
        len: ids.len(),
        ..Default::default()
    };
    for (dst, &id) in p.contacts.iter_mut().zip(ids) {
        *dst = sample(id)
    }
    p
}
#[test]
fn report_batches_honor_stride_and_ignore_tail_padding() {
    let tail = [3, 0, 0, 0, 2, 0, 0, 0, 1, 2, 3, 4, 5, 6, 7, 8];
    let r = reports(&tail).unwrap().collect::<Vec<_>>();
    assert_eq!(r, [[1, 2, 3], [4, 5, 6]]);
}
#[test]
fn reject_broken_raw_sizes_without_allocating() {
    for raw in [
        &[0u8; 5][..],
        &[0; 10],
        &[255; 9],
        &[2, 0, 0, 0, 1, 0, 0, 0, 1],
        &[1, 0, 0, 0, 0, 0, 0, 0],
    ] {
        assert!(reports(raw).is_err());
    }
}
#[test]
fn hybrid_omits_padding_and_includes_tip_up() {
    let mut a = Assembler::default();
    assert!(a.push(&packet(3, 9, &[0, 1]), 10).unwrap().is_none());
    let mut p = packet(0, 9, &[2, 1]);
    p.contacts[0].tip = false;
    let f = a.push(&p, 11).unwrap().unwrap();
    assert_eq!(f.len, 3);
    assert!(!f.slots()[2].tip);
    assert_eq!(f.slots()[2].id, 2);
}
#[test]
fn missing_continuation_never_merges_scans() {
    let mut a = Assembler::default();
    a.push(&packet(2, 9, &[0]), 10).unwrap();
    assert!(a.push(&packet(0, 10, &[1]), 11).unwrap().is_none());
    assert!(a.push(&packet(0, 9, &[1]), 12).unwrap().is_none());
    assert_eq!(
        a.push(&packet(1, 11, &[5]), 13).unwrap().unwrap().slots()[0].id,
        5
    );
}
#[test]
fn new_count_resynchronizes_and_stale_packet_is_dropped() {
    let mut a = Assembler::default();
    a.push(&packet(3, 9, &[0]), 0).unwrap();
    a.push(&packet(2, 10, &[1]), 1).unwrap();
    let f = a.push(&packet(0, 10, &[2]), 5).unwrap().unwrap();
    assert_eq!(f.slots()[0].id, 1);
    a.push(&packet(2, 12, &[0]), 10).unwrap();
    assert!(a.push(&packet(0, 12, &[4]), 60).unwrap().is_none());
}
#[test]
fn explicit_empty_frame_and_extra_up_records() {
    let mut a = Assembler::default();
    let mut z = packet(0, 2, &[0, 0]);
    z.contacts[0].tip = false;
    z.contacts[1].tip = false;
    assert_eq!(a.push(&z, 1).unwrap().unwrap().len, 0);
    for count in 1..=5 {
        let mut z = packet(count, 3, &[0, 1, 2, 3, 4]);
        for c in &mut z.contacts {
            c.tip = false
        }
        assert!(!a.push(&z, 2).unwrap().unwrap().touching());
    }
}
#[test]
fn malformed_frames_fail_closed() {
    let mut a = Assembler::default();
    assert!(a.push(&packet(1, 3, &[]), 20).is_err());
    assert!(a.push(&packet(MAX + 1, 3, &[0]), 20).is_err());
    assert!(a.push(&packet(2, 3, &[1, 1]), 20).is_err());
    let mut p = packet(1, 4, &[1]);
    p.contacts[0].x = f64::NAN;
    assert!(a.push(&p, 30).is_err());
    p.contacts[0].tip = false;
    assert!(a.push(&p, 31).is_ok());
}
#[test]
fn every_slot_count_and_hybrid_partition_gives_the_same_frame() {
    for count in 1..=MAX {
        for capacity in 1..=MAX {
            let mut a = Assembler::default();
            let ids = (0..count as u32).collect::<Vec<_>>();
            let mut complete = None;
            for (i, chunk) in ids.chunks(capacity).enumerate() {
                let mut p = packet(if i == 0 { count } else { 0 }, 5, chunk);
                p.len = capacity;
                for c in &mut p.contacts[chunk.len()..capacity] {
                    *c = sample(0)
                }
                assert!(complete.is_none());
                complete = a.push(&p, 0).unwrap();
            }
            let f = complete.unwrap();
            assert_eq!(f.slots().iter().map(|c| c.id).collect::<Vec<_>>(), ids);
        }
    }
}
#[test]
fn independent_physical_units_signed_axes_and_minimum_offsets() {
    let field = Field {
        bits: 16,
        logical: [100, 1100],
        physical: [0, 1050],
        unit: 0x11,
        exponent: 14,
        ..Default::default()
    };
    assert_eq!(field.millimetres(), Some(105.));
    assert_eq!(field.fraction(600).unwrap(), 0.5);
    assert!(field.fraction(0).is_err());
    let f = Field {
        bits: 12,
        logical: [-1000, 1000],
        physical: [1, 401],
        unit: 0x13,
        exponent: 0xffff_fffe,
        ..field
    };
    assert!((f.millimetres().unwrap() - 101.6).abs() < 1e-6);
    assert_eq!(f.fraction(4096 - 500).unwrap(), 0.25);
    assert_eq!(Field { unit: 0, ..f }.millimetres(), None);
    assert!(Field { bits: 0, ..f }.fraction(33).is_err());
}

fn descriptor() -> Vec<Field> {
    // Deliberately use non-contiguous link numbers, unpaired X/Y resolution,
    // nonzero logical offsets, sparse data indices and reversed cap order.
    let mut fields = vec![];
    for (link, start) in [(3, 0), (11, 7)] {
        for (n, page, usage) in [
            (0, 13, 0x51),
            (1, 13, 0x42),
            (2, 13, 0x47),
            (3, 1, 0x30),
            (4, 1, 0x31),
        ] {
            let y = usage == 0x31;
            fields.push(Field {
                report: 4,
                link,
                page,
                usage,
                index: start + n,
                bits: 16,
                logical: if y { [0, 500] } else { [100, 2100] },
                physical: if y { [0, 500] } else { [0, 1000] },
                unit: 0x11,
                exponent: 14,
            });
        }
    }
    for (index, usage) in [(14, 0x54), (15, 0x56)] {
        fields.push(Field {
            report: 4,
            link: 0,
            page: 13,
            usage,
            index,
            ..Default::default()
        });
    }
    fields.reverse();
    fields
}
fn values() -> Vec<Option<u32>> {
    vec![
        Some(0),
        Some(1),
        Some(1),
        Some(400),
        Some(130),
        None,
        None,
        Some(17),
        Some(1),
        Some(1),
        Some(1500),
        Some(250),
        None,
        None,
        Some(2),
        Some(10),
    ]
}
#[test]
fn descriptor_to_dual_hold_with_split_packets_and_aim() {
    let cfg = Config::parse("speed=10").unwrap();
    let l = Layout::from_fields(&descriptor(), &cfg).unwrap().remove(0);
    assert_eq!(
        (l.capacity(), l.size.width, l.size.height, l.fallback),
        (2, 100., 50., false)
    );
    let mut a = Assembler::default();
    let mut e = Engine::new(cfg);
    for t in 0..2 {
        let mut v = values();
        v[14] = Some(3);
        v[15] = Some(t * 100);
        v[10] = Some(1500 + t * 20);
        v[11] = Some(250 + t * 10);
        assert!(a
            .push(&l.decode(&v).unwrap(), t as u64 * 10)
            .unwrap()
            .is_none());
        v[0] = Some(29);
        v[3] = Some(1800);
        v[14] = Some(0);
        let f = a
            .push(&l.decode(&v).unwrap(), t as u64 * 10)
            .unwrap()
            .unwrap();
        let out = e.update(&f, l.size, t as u64 * 10);
        assert_eq!(
            (out.held, out.dx, out.dy),
            (LEFT | RIGHT, 10 * t as i32, 10 * t as i32)
        );
    }
}
#[test]
fn omitted_flags_are_off_missing_values_are_errors() {
    let l = Layout::from_fields(&descriptor(), &Config::default())
        .unwrap()
        .remove(0);
    let mut v = values();
    v[1] = None;
    v[9] = None;
    let packet = l.decode(&v).unwrap();
    assert!(!packet.contacts[0].tip);
    assert!(!packet.contacts[1].confidence);
    v[10] = None;
    assert!(l.decode(&v).is_err());
    assert!(l.decode(&[]).is_err());
}
#[test]
fn unsupported_descriptors_rejected_before_play() {
    for usage in [0x54, 0x51, 0x42, 0x47, 0x31, 0x30] {
        let fields = descriptor()
            .into_iter()
            .filter(|f| f.usage != usage)
            .collect::<Vec<_>>();
        assert!(Layout::from_fields(&fields, &Config::default()).is_err());
    }
}
#[test]
fn manual_overrides_work_without_scan_time_or_physical_ranges() {
    let mut fields = descriptor();
    fields.retain(|f| f.usage != 0x56);
    for f in &mut fields {
        f.unit = 0
    }
    let l = Layout::from_fields(&fields, &Config::default())
        .unwrap()
        .remove(0);
    assert!(l.fallback);
    let c = Config::parse("width_mm=98\nheight_mm=64").unwrap();
    let l = Layout::from_fields(&fields, &c).unwrap().remove(0);
    assert_eq!((l.size.width, l.size.height, l.fallback), (98., 64., false));
    assert_eq!(l.decode(&values()).unwrap().scan, None);
}

#[test]
fn report_order_beats_arbitrary_collection_numbers_for_padding() {
    let mut fields = descriptor();
    for f in &mut fields {
        if f.link == 3 {
            f.link = 40
        }
    }
    let l = Layout::from_fields(&fields, &Config::default())
        .unwrap()
        .remove(0);
    let mut v = values();
    v[14] = Some(1);
    v[10] = Some(u32::MAX); // the second slot is invalid padding
    let mut a = Assembler::default();
    let f = a.push(&l.decode(&v).unwrap(), 0).unwrap().unwrap();
    assert_eq!(f.slots()[0].id, 0);
    assert_eq!(
        l.scalars().map(|f| f.index).collect::<Vec<_>>(),
        [14, 15, 0, 3, 4, 7, 10, 11]
    );
}
