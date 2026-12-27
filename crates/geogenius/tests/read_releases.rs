//! Which release answers, for every kind of read. The cases come from the Elixir version's
//! `published_test.exs`, `test_cascade.sql` and `boundary_concurrency_test.exs`.

mod support;

use geogenius::Error;
use geogenius::geom::overlay::RelationType;
use geogenius::ids::ReleaseId;
use geogenius::read::{
    AreaMatch, CodeOptions, Filter, Limit, ResolveInput, Snapshot, TraverseOptions,
};
use std::sync::atomic::{AtomicBool, Ordering};
use support::fixture::{Spec, catalog, complete, serving};
use support::fixtures::rect;

/// The same two area keys in every version, with the place moved east and renamed.
fn version(west: f64, name: &str, code: &str) -> Spec {
    let mut spec = Spec::empty();
    spec.measure_relations = true;
    let state = rect(west, 0.0, west + 2.0, 2.0);
    spec.shape("state", "A", "Alpha", state);
    let place = rect(west + 0.5, 0.5, west + 1.0, 1.0);
    spec.shape("place", "P", name, place);
    spec.code("place", "P", "zip", code);
    spec
}

const STATE: &str = "census:state:A";
const PLACE: &str = "census:place:P";

type Read = fn(&Snapshot, &Filter) -> geogenius::Result<Vec<AreaMatch>>;

/// Every read, asked in a way that only the version at longitude 20 answers with the place.
const READS: [(&str, Read); 10] = [
    ("point", |s, f| s.areas_for_point(20.75, 0.75, f)),
    ("shape", |s, f| {
        s.areas_for_geometry(&rect(20.6, 0.6, 20.7, 0.7), f)
    }),
    ("near", |s, f| {
        s.areas_near(20.75, 0.75, 1_000.0, Limit::Default, f)
    }),
    ("code", |s, f| {
        s.areas_by_code("zip", "22222", &CodeOptions::default(), f)
    }),
    ("codes", |s, f| {
        let values = ["22222".to_string()];
        let rows = s.areas_by_code_many("zip", &values, &CodeOptions::default(), f)?;
        Ok(rows.into_iter().map(|row| row.area).collect())
    }),
    ("name", |s, f| {
        s.search_areas("Winterfell", Limit::Default, f)
    }),
    ("resolve", |s, f| {
        let input = ResolveInput {
            name: Some("Winterfell".into()),
            ..ResolveInput::default()
        };
        s.resolve(&input, f)
    }),
    ("children", |s, f| {
        s.children_of(STATE, &TraverseOptions::default(), f)
    }),
    ("ancestors", |s, f| {
        s.ancestors_of(PLACE, &TraverseOptions::default(), f)
    }),
    ("related", |s, f| s.related_areas(STATE, &[], f)),
];

fn only(release: ReleaseId) -> Filter {
    Filter {
        release: Some(release),
        ..Filter::default()
    }
}

#[test]
fn every_read_answers_from_the_release_it_is_given() {
    let (_dir, catalog) = catalog();
    let old = complete(
        &catalog,
        "demo",
        "r1",
        &version(0.0, "Dorne", "11111"),
        true,
    );
    let staged = version(20.0, "Winterfell", "22222");
    let staged = complete(&catalog, "demo", "r2", &staged, false);
    let snapshot = catalog.snapshot().unwrap();
    for (read, run) in READS {
        // Relations hold in both releases, and so do not tell them apart by themselves.
        let in_both = ["children", "ancestors", "related"].contains(&read);
        let rows = run(&snapshot, &only(staged.release_id)).unwrap();
        assert!(!rows.is_empty(), "{read}");
        for row in &rows {
            assert_eq!(row.release_id, staged.release_id, "{read}");
            assert_eq!(row.release_key, "r2", "{read}");
            if row.area_key == PLACE {
                assert_eq!(row.name.as_deref(), Some("Winterfell"), "{read}");
                assert_eq!(row.codes["zip"], ["22222"], "{read}");
            }
        }
        for filter in [Filter::default(), only(old.release_id)] {
            let rows = run(&snapshot, &filter).unwrap();
            assert_eq!(!rows.is_empty(), in_both, "{read}");
            assert!(rows.iter().all(|row| row.release_id == old.release_id));
        }
        // The release and the collection must both agree.
        let elsewhere = Filter {
            collections: vec!["other".into()],
            ..only(staged.release_id)
        };
        assert!(run(&snapshot, &elsewhere).unwrap().is_empty(), "{read}");
        let unknown = run(&snapshot, &only(ReleaseId::new()));
        assert!(matches!(unknown, Err(Error::NotFound(_))), "{read}");
    }
    let shape = |filter| snapshot.boundary(PLACE, filter).unwrap().unwrap().geom;
    assert_ne!(shape(&only(staged.release_id)), shape(&Filter::default()));
}

#[test]
fn every_read_hides_retired_areas_unless_asked() {
    let mut spec = version(20.0, "Winterfell", "22222");
    spec.retire("place:P");
    let (_dir, catalog) = serving(&spec);
    let snapshot = catalog.snapshot().unwrap();
    let all = Filter {
        include_retired: true,
        ..Filter::default()
    };
    let has_place = |rows: Vec<AreaMatch>| rows.iter().any(|row| row.area_key == PLACE);
    for (read, run) in READS {
        assert!(
            !has_place(run(&snapshot, &Filter::default()).unwrap()),
            "{read}"
        );
        // The place is not its own ancestor.
        let expected = read != "ancestors";
        assert_eq!(has_place(run(&snapshot, &all).unwrap()), expected, "{read}");
    }
    assert!(
        snapshot
            .boundary(PLACE, &Filter::default())
            .unwrap()
            .is_none()
    );
    assert!(snapshot.boundary(PLACE, &all).unwrap().is_some());
}

#[test]
fn a_blank_seed_is_refused_not_skipped() {
    let (_dir, catalog) = serving(&version(0.0, "Dorne", "11111"));
    let snapshot = catalog.snapshot().unwrap();
    let (walk, all) = (TraverseOptions::default(), Filter::default());
    let seeds = [STATE.to_string(), " ".to_string()];
    for result in [
        snapshot.children_of_many(&seeds, &walk, &all),
        snapshot.ancestors_of_many(&seeds, &walk, &all),
        snapshot.related_areas_many(&seeds, &[], &all),
        snapshot.areas_by_code_many("zip", &seeds, &CodeOptions::default(), &all),
    ] {
        assert!(
            matches!(result, Err(Error::InvalidArgument(_))),
            "{result:?}"
        );
    }
}

/// Publishing, retiring, deleting and reading at once. A reader always finds one whole
/// release, and the published release is never a retired one.
#[test]
fn readers_always_find_a_whole_release_while_others_publish_and_retire() {
    let (_dir, catalog) = catalog();
    complete(&catalog, "demo", "r0", &version(0.0, "Town 0", "0"), true);
    let done = AtomicBool::new(false);
    std::thread::scope(|scope| {
        let readers: Vec<_> = (0..3)
            .map(|_| {
                scope.spawn(|| {
                    let mut reads = 0;
                    while !done.load(Ordering::SeqCst) || reads == 0 {
                        let snapshot = catalog.snapshot().unwrap();
                        let release = snapshot.releases().remove(0);
                        let rows = snapshot.areas_for_point(0.75, 0.75, &Filter::default());
                        let rows = rows.unwrap();
                        assert_eq!(rows.len(), 2);
                        let number = release.release_key.trim_start_matches('r');
                        assert_eq!(rows[0].name, Some(format!("Town {number}")));
                        assert_eq!(rows[0].codes["zip"], [number]);
                        reads += 1;
                    }
                })
            })
            .collect();
        let retiring = scope.spawn(|| {
            while !done.load(Ordering::SeqCst) {
                let report = catalog.retire_releases("demo", 1).unwrap();
                let published = catalog.published_release("demo").unwrap().unwrap();
                assert!(published.retired_at.is_none());
                assert!(report.retired.iter().all(|r| r.id != published.id));
                catalog.gc().unwrap();
            }
        });
        for i in 1..=12 {
            let spec = version(0.0, &format!("Town {i}"), &i.to_string());
            complete(&catalog, "demo", &format!("r{i}"), &spec, true);
        }
        done.store(true, Ordering::SeqCst);
        retiring.join().unwrap();
        for reader in readers {
            reader.join().unwrap();
        }
    });
    let published = catalog.published_release("demo").unwrap().unwrap();
    assert_eq!(published.release_key, "r12");
}

#[test]
fn resolve_looks_only_at_direct_children_of_the_parent() {
    let mut spec = version(0.0, "Dorne", "11111");
    spec.shape("zip", "Z", "Dorne", rect(0.6, 0.6, 0.7, 0.7));
    spec.measure_relations = false;
    spec.relate("state:A", "place:P", RelationType::Contains);
    spec.relate("place:P", "zip:Z", RelationType::Contains);
    let (_dir, catalog) = serving(&spec);
    let input = ResolveInput {
        name: Some("Dorne".into()),
        parent_area_key: Some(STATE.into()),
        ..ResolveInput::default()
    };
    let snapshot = catalog.snapshot().unwrap();
    let rows = snapshot.resolve(&input, &Filter::default()).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].area_key, PLACE);
}

#[test]
fn publishing_and_rolling_back_switch_every_read_at_once() {
    let (_dir, catalog) = catalog();
    let mut second = Spec::empty();
    second.shape("state", "G", "Gamma", rect(30.0, 30.0, 31.0, 31.0));
    let first = version(0.0, "Dorne", "11111");
    let r1 = complete(&catalog, "demo", "r1", &first, true).release_id;
    // What is served: areas by search, a shape and a relation of r1, and a shape of r2.
    let served = || {
        let snapshot = catalog.snapshot().unwrap();
        let (walk, all) = (TraverseOptions::default(), Filter::default());
        (
            snapshot
                .search_areas("Alpha", Limit::Default, &all)
                .unwrap()
                .len(),
            snapshot.boundary(STATE, &all).unwrap().is_some(),
            snapshot.children_of(STATE, &walk, &all).unwrap().len(),
            snapshot.boundary("census:state:G", &all).unwrap().is_some(),
        )
    };
    let (of_first, of_second) = ((1, true, 1, false), (0, false, 0, true));
    assert_eq!(served(), of_first);
    let r2 = complete(&catalog, "demo", "r2", &second, false).release_id;
    assert_eq!(served(), of_first);
    catalog.publish(&r2).unwrap();
    assert_eq!(served(), of_second);
    assert_eq!(catalog.rollback("demo").unwrap().now.id, r1);
    assert_eq!(served(), of_first);
    // Retiring the release that was rolled away from changes nothing that is served.
    assert_eq!(catalog.retire_releases("demo", 1).unwrap().retired.len(), 1);
    assert_eq!(served(), of_first);
}

#[test]
fn each_release_keeps_its_own_declarations() {
    let (_dir, catalog) = catalog();
    let mut first = version(0.0, "Dorne", "11111");
    first.types[0].requires_geometry = Some(false);
    let mut staged = first.clone();
    staged.authorities[0].name = "Candidate".into();
    staged.types[0].rank = 5;
    staged.requires_geometry = true;
    let r1 = complete(&catalog, "demo", "r1", &first, true);
    let r2 = complete(&catalog, "demo", "r2", &staged, false);
    let declared = |run| {
        support::registry::release_texts(
            &catalog.layout().data_path(run),
            "SELECT (SELECT name FROM authority) || ' ' || rank || ' ' ||
                (SELECT requires_geometry FROM policy) AS v FROM area_type WHERE key = 'state'",
        )
    };
    assert_eq!(declared(&r1.run_id), ["Census 10 0"]);
    assert_eq!(declared(&r2.run_id), ["Candidate 5 1"]);
    let snapshot = catalog.snapshot().unwrap();
    let rank = |filter: &Filter| {
        snapshot
            .search_areas("Alpha", Limit::Default, filter)
            .unwrap()[0]
            .type_rank
    };
    assert_eq!(rank(&Filter::default()), 10);
    assert_eq!(rank(&only(r2.release_id)), 5);
    let file = catalog.layout().data_path(&r1.run_id);
    assert!(geogenius::verify::inspect_release(&file).unwrap().report.ok);
}

#[test]
fn a_release_file_that_is_another_ones_is_refused() {
    let (_dir, catalog) = catalog();
    let r1 = complete(&catalog, "demo", "r1", &version(0.0, "Old", "1"), false);
    let r2 = complete(&catalog, "demo", "r2", &version(5.0, "New", "2"), true);
    let path = |run_id| catalog.layout().data_path(run_id);
    std::fs::copy(path(&r1.run_id), path(&r2.run_id)).unwrap();
    let wrong = format!(
        "the release file names run {}, expected {}",
        r1.run_id, r2.run_id
    );
    let error = catalog.snapshot().err().unwrap();
    assert!(
        matches!(&error, Error::Constraint(said) if *said == wrong),
        "{error}"
    );

    // One that is asked for by its id too.
    complete(&catalog, "demo", "r3", &version(9.0, "Newest", "3"), true);
    let snapshot = catalog.snapshot().unwrap();
    let all = |release| snapshot.areas_for_point(0.5, 0.5, &only(release));
    assert!(all(r1.release_id).is_ok());
    let error = all(r2.release_id).unwrap_err();
    assert!(
        matches!(&error, Error::Constraint(said) if *said == wrong),
        "{error}"
    );
}

#[test]
fn a_release_without_boundaries_answers_every_read_that_needs_none() {
    let mut spec = Spec::empty();
    for declared in &mut spec.types {
        declared.requires_geometry = Some(false);
    }
    spec.area("state", "GA", "Georgia");
    spec.area("place", "atlanta", "Atlanta").centroid = Some((-84.388, 33.749));
    spec.code("place", "atlanta", "postal", "30301");
    spec.relate("state:GA", "place:atlanta", RelationType::Contains);
    let (_dir, catalog) = catalog();
    let done = complete(&catalog, "demo", "r1", &spec, true);
    let file = catalog.layout().data_path(&done.run_id);
    let report = geogenius::verify::inspect_release(&file).unwrap().report;
    assert!(report.ok, "{:?}", report.failures);
    assert_eq!((report.area_count, report.boundary_count), (2, 0));

    let snapshot = catalog.snapshot().unwrap();
    let (walk, all) = (TraverseOptions::default(), Filter::default());
    let (state, city) = ("census:state:GA", "census:place:atlanta");
    for area in [state, city] {
        assert_eq!(snapshot.boundary(area, &all).unwrap(), None);
    }
    let (lon, lat) = (-84.388, 33.749);
    assert!(snapshot.areas_for_point(lon, lat, &all).unwrap().is_empty());
    for (read, rows, expected) in [
        (
            "near",
            snapshot.areas_near(lon, lat, 1_000.0, Limit::Default, &all),
            city,
        ),
        (
            "code",
            snapshot.areas_by_code("postal", "30301", &CodeOptions::default(), &all),
            city,
        ),
        (
            "name",
            snapshot.search_areas("Atl", Limit::Default, &all),
            city,
        ),
        ("children", snapshot.children_of(state, &walk, &all), city),
        ("ancestors", snapshot.ancestors_of(city, &walk, &all), state),
    ] {
        let rows = rows.unwrap();
        assert_eq!(rows.len(), 1, "{read}");
        assert_eq!(rows[0].area_key, expected, "{read}");
    }
}
