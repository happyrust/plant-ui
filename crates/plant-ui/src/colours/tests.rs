use super::*;

fn design() -> Palette {
    Palette::compile(Profile::builtin(ColourScheme::E3dDesign))
}
fn with(entries: &[(&str, &str)]) -> Facts {
    Facts {
        attributes: entries
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect(),
        ..Default::default()
    }
}
#[test]
fn pack_complete_and_each_predicate_handles_absence() {
    let pack = design();
    let mut ids = HashSet::new();
    let mut predicates = 0;
    assert_eq!(pack.by_type.len(), 89);
    assert_eq!(pack.rows.len(), 157);
    for (r, c) in &pack.rows {
        assert!(ids.insert(&r.id));
        r.valid().unwrap_or_else(|e| panic!("{}: {e}", r.id));
        assert_eq!(parse_colour(&r.colour).unwrap().to_be_bytes()[1..], c[0..3]);
        if r.when.is_empty() {
            assert_eq!(r.matches(&Facts::default()), Some(true));
            continue;
        }
        predicates += 1;
        assert_eq!(r.matches(&Facts::default()), None);
        let mut f = Facts::default();
        for [key, op, val] in &r.when[0] {
            f.attributes.insert(
                key.clone(),
                if op == "ne" {
                    "other".into()
                } else {
                    val.clone()
                },
            );
        }
        assert_eq!(r.matches(&f), Some(true), "{}", r.name);
        for [key, op, val] in r.when.iter().flatten() {
            f.attributes.insert(
                key.clone(),
                if op == "ne" {
                    val.clone()
                } else {
                    "NO_MATCH".into()
                },
            );
        }
        assert_eq!(r.matches(&f), Some(false), "{}", r.name);
    }
    assert_eq!(predicates, 105);
}
#[test]
fn design_order_and_unknown_are_not_wildcards() {
    let p = design();
    let paint = |n: &str, k: &[(&str, &str)]| p.resolve(n, &with(k), [255; 4]);
    assert_eq!(paint("GENSEC", &[]).source, Source::Missing(1));
    assert_eq!(
        paint("GENSEC", &[("stru_purp", "CPUS")]).source,
        Source::Rule(1)
    );
    assert_eq!(
        paint("GENSEC", &[("stru_purp", "GB")]).source,
        Source::Rule(3)
    );
    assert_eq!(
        paint(
            "DAMP",
            &[("bran_owner_type", "HVAC"), ("prop_subt", "FIRE")]
        )
        .source,
        Source::Rule(128)
    );
    assert_eq!(
        paint(
            "ATTA",
            &[("bran_owner_type", "HVAC"), ("prop_type", "PENI")]
        )
        .source,
        Source::Rule(35)
    );
    assert_eq!(
        paint("AREADEF", &[("owner_type", "BBLOCK")]).source,
        Source::Rule(28)
    );
    assert_eq!(paint("CWBRAN", &[("iclass", "")]).source, Source::Rule(11));
    assert_eq!(paint("CWBRAN", &[]).source, Source::Missing(11));
    assert_eq!(
        paint("PANE", &[("owner_type", "FRMW")]).rgba,
        [255, 211, 170, 191]
    );
    assert_eq!(
        paint("PANE", &[("owner_type", "ROOM")]).source,
        Source::Fallback
    );
    assert_eq!(paint(" pipe ", &[]).rgba, [0, 188, 0, 255]);
    assert_eq!(paint("PCLA", &[]).rgba, [188, 141, 125, 255]);
    assert_eq!(
        p.resolve(
            "TUBI",
            &Facts {
                inherited_type: Some("PIPE".into()),
                ..Default::default()
            },
            [1, 1, 1, 90]
        )
        .rgba,
        [0, 188, 0, 90]
    );
}
#[test]
fn scheme_changes_roundtrip_keep_independent_colours() {
    let mut personal = Profiles::default();
    let mut p = Profile::builtin(ColourScheme::Engineering);
    let mut pipe = p.rules()[0].clone();
    pipe.colour = "#102030".into();
    pipe.translucency = 25;
    p.put(pipe);
    p.states[0] = Some("red".into());
    let s = serde_json::to_string(&p).unwrap();
    assert_eq!(Profile::import(&s).unwrap(), p);
    assert!(Profile::import(&s.replace("#102030", "#ZZ")).is_err());
    assert!(Profile::import(&s.replace("\"version\":1", "\"version\":1,\"version\":1")).is_err());
    let p = Palette::compile(p);
    assert_eq!(
        p.resolve("TUBI", &Facts::default(), [255; 4]).rgba,
        [16, 32, 48, 191]
    );
    assert_eq!(
        p.resolve("TRAY", &Facts::default(), [255; 4]).rgba,
        [0, 188, 0, 255]
    );
    personal.insert(p.profile.clone());
    personal.insert(p.profile);
    personal.validate().unwrap();
    assert_eq!(personal.items.len(), 2);
    assert_ne!(personal.items[0].id, personal.items[1].id);
    assert_eq!(parse_colour("293"), Some(0xbdbdbd));
    assert_eq!(parse_colour("194"), Some(0x454568));
    assert_eq!(parse_colour("magenta"), Some(0xff00ff));
    assert_eq!(parse_colour("11"), Some(0xbc7d8d));
    assert_eq!(parse_colour("0"), None);
    assert_eq!(parse_colour("286"), None);
}

#[test]
fn enabled_reorder_and_import_are_consistent() {
    let mut p = Profile::builtin(ColourScheme::E3dDesign);
    let mut custom = Rule::simple("user.override", "个人兜底", "PIPE", "red");
    p.put(custom.clone());
    let last: Vec<_> = p.rules().iter().map(|v| v.id.clone()).collect();
    let resolve = |p: &Profile| {
        Palette::compile(p.clone())
            .resolve("PIPE", &Facts::default(), [255; 4])
            .rgba
    };
    assert_eq!(resolve(&p), [0, 188, 0, 255]);
    p.order = last;
    p.order.rotate_right(1);
    p.validate().unwrap();
    assert_eq!(resolve(&p), [188, 0, 0, 255]);
    custom.disabled = true;
    p.put(custom.clone());
    p.validate().unwrap();
    assert_eq!(resolve(&p), [0, 188, 0, 255]);
    p.order.pop();
    assert!(p.validate().is_err());
    custom.when = vec![vec![["not_a_field".into(), "eq".into(), "xyz".into()]]];
    assert!(custom.valid().is_err());
    assert!(Profile::import(&" ".repeat(1_048_577)).is_err());
}
#[test]
fn raw_colour_history_is_never_displayed_as_a_model_override() {
    let d = design();
    let original = [33, 44, 55, 99];
    let facts = Facts {
        explicit_rgb: Some([2, 4, 6]),
        ..Default::default()
    };
    let p = d.resolve("PIPE", &facts, original);
    assert_eq!(p.source, Source::Explicit);
    assert_eq!(p.rgba, [2, 4, 6, 99]);
    assert_eq!(
        d.resolve("DAMP", &with(&[("bran_owner_type", "OTHER")]), original)
            .source,
        Source::Fallback
    );
    assert!(parse_colour("#00000G").is_none());
    assert_eq!(parse_colour("lightgrey"), Some(0xbdbdbd));
}

#[test]
fn bench_palette_resolution() {
    use std::hint::black_box;
    let p = design();
    let sets = [
        ("PANE", with(&[("owner_type", "FRMW")])),
        ("PIPE", Facts::default()),
        ("GENSEC", with(&[("stru_purp", "CPUS")])),
        (
            "DAMP",
            with(&[("bran_owner_type", "HVAC"), ("prop_subt", "FIRE")]),
        ),
        ("CWBRAN", with(&[("iclass", "COMM")])),
    ];
    let mut rounds = Vec::new();
    for _ in 0..5 {
        let start = std::time::Instant::now();
        for i in 0..100000 {
            let (kind, f) = &sets[i % sets.len()];
            black_box(p.resolve(black_box(kind), black_box(f), [255; 4]));
        }
        rounds.push(start.elapsed().as_micros());
    }
    rounds.sort_unstable();
    eprintln!(
        "100k palette resolutions in microseconds (sorted, {}): {rounds:?}",
        if cfg!(debug_assertions) {
            "debug"
        } else {
            "release"
        }
    );
}

#[test]
fn missing_fields_exclude_disproved_groups_and_custom_priority_is_stable() {
    let mut a = Rule::simple("user.1", "first", "PIPE", "red");
    a.when = vec![
        vec![
            ["owner_type".into(), "eq".into(), "X".into()],
            ["prop_type".into(), "eq".into(), "Y".into()],
        ],
        vec![["purp".into(), "eq".into(), "A".into()]],
    ];
    assert_eq!(
        a.missing_fields(&with(&[("owner_type", "NOT_X")])),
        vec!["purp"]
    );
    assert!(a.missing_fields(&with(&[("purp", "A")])).is_empty());
    let mut p = Profile::builtin(ColourScheme::Engineering);
    p.put(a.clone());
    p.put(Rule::simple("user.2", "second", "PIPE", "green"));
    a.colour = "blue".into();
    p.put(a.clone());
    assert_eq!(p.changes[0], a);
    p.name = "  e3d 3.1 · DESIGN ".into();
    let mut profiles = Profiles::default();
    profiles.insert(p.clone());
    profiles.insert(p);
    profiles.validate().unwrap();
}
