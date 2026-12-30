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

#[test]
fn unresolved_parents_are_distinct_from_no_drawable_parent() {
    let p = design();
    let normal = [9, 10, 11, 255];
    for noun in ["TUBI", "BOX", "CYLI", "EXTR", "NOZZ", "ELBO", "VALV"] {
        let result = p.resolve(noun, &Facts::default(), normal);
        assert_eq!(result.source, Source::ParentUnknown, "{noun}");
        assert!(result.source.needs_lookup());
        let absent = Facts {
            inheritance: Inheritance::None,
            ..Default::default()
        };
        assert_eq!(p.resolve(noun, &absent, normal).source, Source::Fallback);
    }
    assert!(
        !p.resolve("HNUT", &Facts::default(), normal)
            .source
            .needs_lookup()
    );
    for (noun, parent, expected) in [
        ("TUBI", "PIPE", [0, 188, 0, 255]),
        ("BOX", "EQUI", [255, 190, 0, 255]),
    ] {
        let mut f = Facts {
            inheritance: Inheritance::Confirmed {
                refno: "7/1".into(),
                noun: parent.into(),
                attributes: Default::default(),
            },
            ..Default::default()
        };
        let paint = p.resolve(noun, &f, normal);
        assert_eq!(paint.rgba, expected);
        assert!(matches!(paint.source, Source::Inherited(_)));
        f.explicit_rgb = Some([3, 4, 5]);
        assert_eq!(p.resolve(noun, &f, normal).rgba, [3, 4, 5, 255]);
    }
}
#[test]
fn parent_terms_are_evaluated_in_the_parent_context() {
    let p = design();
    let mut f = with(&[("zone_purp", "CABL")]);
    f.inheritance = Inheritance::Confirmed {
        refno: "7/2".into(),
        noun: "BRAN".into(),
        attributes: Default::default(),
    };
    assert!(matches!(
        p.resolve("TUBI", &f, [255; 4]).source,
        Source::ParentMissing(_)
    ));
    if let Inheritance::Confirmed { attributes, .. } = &mut f.inheritance {
        attributes.insert("zone_purp".into(), "HVAC".into());
    }
    let paint = p.resolve("TUBI", &f, [255; 4]);
    assert_eq!(paint.rgba, [141, 188, 0, 255]);
    assert!(matches!(paint.source, Source::Inherited(_)));
    f.conflict = true;
    assert_eq!(p.resolve("TUBI", &f, [255; 4]).source, Source::Conflict);
}
#[test]
fn conflicting_geometry_overrides_and_complementary_fields_do_not_depend_on_order() {
    let a = with(&[("iclass", "")]);
    let mut b = with(&[("owner_type", "FRMW")]);
    b.explicit_rgb = Some([1, 2, 3]);
    let mut first = a.clone();
    first.merge_record(&b);
    let mut last = b.clone();
    last.merge_record(&a);
    assert_eq!(first, last);
    assert!(!last.conflict);
    assert_eq!(last.attributes["iclass"], "");
    assert_eq!(last.explicit_rgb, Some([1, 2, 3]));
    b.explicit_rgb = Some([7, 8, 9]);
    last.merge_record(&b);
    assert!(last.conflict);
}

#[test]
fn branch_colour_precedes_pipe_but_never_an_explicit_override() {
    let palette = design();
    for noun in ["ELBO", "TUBI"] {
        let mut f = with(&[
            ("owner_type", if noun == "ELBO" { "BRAN" } else { "PIPE" }),
            ("zone_purp", "CABL"),
        ]);
        f.branch_record = noun == "TUBI";
        f.inheritance = Inheritance::Confirmed {
            refno: "7/51".into(),
            noun: "PIPE".into(),
            attributes: Default::default(),
        };
        let resolve = |f: &Facts| palette.resolve(noun, f, [255; 4]);
        let cable = resolve(&f);
        assert_eq!(cable.rgba, [255, 255, 0, 255]);
        assert!(matches!(cable.source, Source::Inherited(_)));
        f.attributes.remove("zone_purp");
        assert!(matches!(resolve(&f).source, Source::Missing(_)));
        f.attributes.insert("zone_purp".into(), "PROC".into());
        assert_eq!(resolve(&f).rgba, [0, 188, 0, 255]);
        f.explicit_rgb = Some([9, 18, 137]);
        assert_eq!(resolve(&f).rgba, [9, 18, 137, 255]);
    }
}

#[test]
#[ignore = "requires the matching gen-model AMS /ALL colour evidence stream"]
fn ams_design_source_audit() {
    use std::io::{BufRead, Write};
    let rows = std::path::PathBuf::from(std::env::var_os("PLANT_COLOUR_AUDIT_ROWS").unwrap());
    let dest = std::path::PathBuf::from(std::env::var_os("PLANT_COLOUR_AUDIT_OUTPUT").unwrap());
    assert!(dest.is_absolute() && rows.is_absolute());
    #[cfg(windows)]
    assert!(
        !dest
            .to_string_lossy()
            .to_ascii_lowercase()
            .starts_with("c:")
    );
    let palette = design();
    let input = std::io::BufReader::new(std::fs::File::open(rows).unwrap());
    let mut output = std::io::BufWriter::new(std::fs::File::create_new(dest).unwrap());
    let mut versions = BTreeMap::new();
    let mut counts = BTreeMap::<&str, usize>::new();
    let mut requested = 0usize;
    let mut seen = HashSet::new();
    writeln!(
        output,
        "dbnum,session,refno,noun,source,rule,rgb,alpha,edges,parent,missing"
    )
    .unwrap();
    for line in input.lines() {
        let row: serde_json::Value = serde_json::from_str(&line.unwrap()).unwrap();
        if let Some(db) = row["db"].as_u64() {
            let version = row["session"].as_u64().unwrap();
            assert!(version > 0 && versions.insert(db, version).is_none());
            requested += row["requested"].as_u64().unwrap() as usize;
            continue;
        }
        let db = row["dbnum"].as_u64().unwrap();
        let session = versions[&db];
        let id = row["refno"].as_str().unwrap();
        assert!(id.bytes().all(|b| b.is_ascii_digit() || b == b'/') && seen.insert(id.to_owned()));
        if row["missing"] == true {
            writeln!(output, "{db},{session},{id},,absent,,,,,,").unwrap();
            *counts.entry("absent").or_default() += 1;
            continue;
        }
        let noun = row["noun"].as_str().unwrap();
        assert!(noun.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'));
        let facts: Facts = serde_json::from_value(row["facts"].clone()).unwrap();
        let paint = palette.resolve(noun, &facts, [255; 4]);
        let (status, idx) = match paint.source {
            Source::Explicit => ("explicit", None),
            Source::Rule(i) => ("direct", Some(i)),
            Source::Inherited(i) => ("inherited", Some(i)),
            Source::Missing(i) => ("missing", Some(i)),
            Source::ParentMissing(i) => ("parent_missing", Some(i)),
            Source::ParentUnknown => ("unknown", None),
            Source::Fallback => ("fallback", None),
            Source::Conflict => ("conflict", None),
        };
        let rule = idx.map(|i| palette.row(i).unwrap());
        let missing = match (paint.source, rule) {
            (Source::Missing(_), Some(r)) => r.missing_fields(&facts).join("|"),
            (Source::ParentMissing(_), Some(r)) => {
                r.missing_terms(facts.parent_attributes()).join("|")
            }
            _ => String::new(),
        };
        let parent = match &facts.inheritance {
            Inheritance::Confirmed { noun, refno, .. } => format!("{noun} {refno}"),
            _ => String::new(),
        };
        assert!(
            parent
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b" _/".contains(&b))
        );
        let [r, g, b, a] = paint.rgba;
        let label = rule.map_or("", |r| r.id.as_str());
        writeln!(output,"{db},{session},{id},{noun},{status},{label},#{r:02X}{g:02X}{b:02X},{a},{},{parent},{missing}",paint.edges).unwrap();
        *counts.entry(status).or_default() += 1;
    }
    output.flush().unwrap();
    assert!(!versions.is_empty() && requested > 0);
    assert_eq!(seen.len(), requested);
    assert_eq!(counts.values().sum::<usize>(), requested);
    assert_eq!(counts.get("absent"), None);
    assert_eq!(counts.get("conflict"), None);
    eprintln!(
        "AMS-SOURCE libraries={} requested={requested} counts={counts:?}",
        versions.len()
    );
}
