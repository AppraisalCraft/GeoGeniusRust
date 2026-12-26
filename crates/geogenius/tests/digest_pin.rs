mod support;

use geogenius::geom::geodesic::{area_m2, distance_to_m};
use geogenius::geom::prepare::accept;
use geogenius::verify::structural_digest;
use support::fixtures::{rect, small_fixture};
use tempfile::TempDir;

const FIXTURE_DIGEST: &str = "9e12c86e71a321e82733934b09ec958ffc969efd95be2da6c2817eeff1cf0722";

const PINNED_AREAS: [f64; 10] = [
    12308778361.469452,
    24619443759.277206,
    909307475358.5195,
    12308778361.469452,
    49238887518.55441,
    3029449268.394951,
    7892061583.206543,
    12254063684.87748,
    12144824143.115921,
    11548563398.867828,
];
const PINNED_DISTANCES: [f64; 10] = [
    0.0,
    222630.55747958372,
    62402.98527822008,
    0.0,
    156876.14940188665,
    54785.80602572494,
    111139.12522889776,
    110563.45239796286,
    110635.84878215777,
    104312.05248932177,
];

#[test]
fn fixture_release_digest_is_pinned() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("fixture.ggr");
    let mut writer = small_fixture(&path);
    let digest = structural_digest(writer.connection()).unwrap();
    assert_eq!(digest, FIXTURE_DIGEST);
}

#[test]
fn derived_measurements_are_within_tolerance_of_pinned_values() {
    let shapes = [
        accept(&rect(0.0, 0.0, 1.0, 1.0)).unwrap().geom,
        accept(&rect(0.0, 0.0, 2.0, 1.0)).unwrap().geom,
        accept(&rect(-10.0, 40.0, 10.0, 45.0)).unwrap().geom,
        accept(&rect(179.0, 0.0, 180.0, 1.0)).unwrap().geom,
        accept(&rect(-1.0, -1.0, 1.0, 1.0)).unwrap().geom,
        accept(&rect(10.0, 10.0, 10.5, 10.5)).unwrap().geom,
        accept(&rect(0.0, 50.0, 1.0, 51.0)).unwrap().geom,
        accept(&rect(-20.0, 5.0, -19.0, 6.0)).unwrap().geom,
        accept(&rect(30.0, -10.0, 31.0, -9.0)).unwrap().geom,
        accept(&rect(100.0, 20.0, 101.0, 21.0)).unwrap().geom,
    ];
    for (index, geom) in shapes.iter().enumerate() {
        let measured = area_m2(geom);
        let pinned = PINNED_AREAS[index];
        let scale = pinned.abs().max(measured.abs()).max(1.0);
        assert!(
            (measured - pinned).abs() <= 1e-9 * scale,
            "area {index}: {measured} vs {pinned}"
        );
    }
    let points = [
        (0.5, 0.5, &shapes[0]),
        (3.0, 0.5, &shapes[0]),
        (0.0, 46.0, &shapes[2]),
        (180.0, 0.5, &shapes[3]),
        (2.0, 2.0, &shapes[4]),
        (11.0, 10.2, &shapes[5]),
        (0.5, 52.0, &shapes[6]),
        (-19.5, 7.0, &shapes[7]),
        (30.5, -8.0, &shapes[8]),
        (102.0, 20.5, &shapes[9]),
    ];
    for (index, (lon, lat, geom)) in points.into_iter().enumerate() {
        let measured = distance_to_m(geom, lon, lat);
        let pinned = PINNED_DISTANCES[index];
        let scale = pinned.abs().max(measured.abs()).max(1.0);
        assert!(
            (measured - pinned).abs() <= 1e-9 * scale,
            "distance {index}: {measured} vs {pinned}"
        );
    }
}
