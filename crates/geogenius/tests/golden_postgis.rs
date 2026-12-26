//! Tier B comparisons. Distance, area, overlay and trigram bodies are completed by Tasks 5–7.

use geo::HausdorffDistance;
use geo_types::{Coord, Geometry, LineString, MultiPolygon, Polygon};
use geogenius::geom::covers::covers_point;
use geogenius::geom::prepare::accept;
use std::path::PathBuf;

fn postgis_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../conformance/golden/postgis")
}

fn require_recorded(name: &str) -> PathBuf {
    let path = postgis_dir().join(name);
    if !path.exists() {
        panic!("tier B not recorded: run conformance/record.sql");
    }
    path
}

fn load(name: &str) -> serde_json::Value {
    let path = require_recorded(name);
    let text = std::fs::read_to_string(&path).unwrap();
    serde_json::from_str(&text).unwrap()
}

fn polygon(exterior: &[[f64; 2]], holes: &[&[[f64; 2]]]) -> MultiPolygon<f64> {
    let ring = |points: &[[f64; 2]]| {
        LineString(points.iter().map(|p| Coord { x: p[0], y: p[1] }).collect())
    };
    MultiPolygon(vec![Polygon::new(
        ring(exterior),
        holes.iter().map(|hole| ring(hole)).collect(),
    )])
}

struct DistanceCase {
    geom: MultiPolygon<f64>,
    lon: f64,
    lat: f64,
    sliver: bool,
    stated: Option<f64>,
}

fn distance_input(id: &str) -> Option<DistanceCase> {
    let rect_45 = polygon(
        &[
            [-10.0, 40.0],
            [10.0, 40.0],
            [10.0, 45.0],
            [-10.0, 45.0],
            [-10.0, 40.0],
        ],
        &[],
    );
    let named = |geom, lon, lat, sliver, stated| {
        Some(DistanceCase {
            geom,
            lon,
            lat,
            sliver,
            stated,
        })
    };
    let known = match id {
        "competing-edge" => named(
            polygon(
                &[
                    [1.0, 0.0],
                    [2.0, 0.0],
                    [2.0, 2.0],
                    [0.0, 2.0],
                    [0.0, 1.001],
                    [1.0, 1.001],
                    [1.0, 0.0],
                ],
                &[],
            ),
            0.0,
            0.0,
            false,
            None,
        ),
        "antimeridian-square" => named(
            polygon(
                &[
                    [179.0, 0.0],
                    [180.0, 0.0],
                    [180.0, 1.0],
                    [179.0, 1.0],
                    [179.0, 0.0],
                ],
                &[],
            ),
            -179.5,
            0.5,
            false,
            None,
        ),
        "north-of-45" => named(rect_45.clone(), 0.0, 46.0, false, None),
        "sliver-north-outside" => named(rect_45.clone(), 0.0, 45.2, true, Some(26511.817)),
        "sliver-south-inside" => named(rect_45, 0.0, 40.2, true, Some(0.0)),
        "inside-square" => named(
            polygon(
                &[[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0], [0.0, 0.0]],
                &[],
            ),
            0.5,
            0.5,
            false,
            None,
        ),
        "pole-near" => named(
            polygon(
                &[
                    [-1.0, 89.5],
                    [1.0, 89.5],
                    [1.0, 89.8],
                    [-1.0, 89.8],
                    [-1.0, 89.5],
                ],
                &[],
            ),
            0.0,
            89.0,
            false,
            None,
        ),
        "antimeridian-probe" => named(
            polygon(
                &[
                    [179.0, -0.5],
                    [179.5, -0.5],
                    [179.5, 0.5],
                    [179.0, 0.5],
                    [179.0, -0.5],
                ],
                &[],
            ),
            180.0,
            0.0,
            false,
            None,
        ),
        _ => None,
    };
    if known.is_some() {
        return known;
    }
    let rest = id.strip_prefix("grid-")?;
    let start = usize::from(rest.starts_with('-'));
    let dash = rest[start..].find('-')? + start;
    named(
        polygon(
            &[[0.0, 0.0], [2.0, 0.0], [2.0, 2.0], [0.0, 2.0], [0.0, 0.0]],
            &[],
        ),
        rest[..dash].parse().ok()?,
        rest[dash + 1..].parse().ok()?,
        false,
        None,
    )
}

fn area_input(id: &str) -> Option<MultiPolygon<f64>> {
    Some(match id {
        "one-degree-ccw" => polygon(
            &[[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0], [0.0, 0.0]],
            &[],
        ),
        "one-degree-cw" => polygon(
            &[[0.0, 0.0], [0.0, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.0]],
            &[],
        ),
        "antimeridian-band" => polygon(
            &[
                [-179.0, 0.0],
                [179.0, 0.0],
                [179.0, 1.0],
                [-179.0, 1.0],
                [-179.0, 0.0],
            ],
            &[],
        ),
        "antimeridian-band-reversed" => polygon(
            &[
                [-179.0, 0.0],
                [-179.0, 1.0],
                [179.0, 1.0],
                [179.0, 0.0],
                [-179.0, 0.0],
            ],
            &[],
        ),
        "square-with-hole" => polygon(
            &[[0.0, 0.0], [2.0, 0.0], [2.0, 2.0], [0.0, 2.0], [0.0, 0.0]],
            &[&[[0.5, 0.5], [0.5, 1.5], [1.5, 1.5], [1.5, 0.5], [0.5, 0.5]]],
        ),
        _ => return None,
    })
}

#[test]
fn distance_matches_postgis() {
    let recorded = load("distance.json");
    for case in recorded.as_array().unwrap() {
        let id = case["id"].as_str().unwrap();
        let postgis = case["distance_m"].as_f64().unwrap();
        let input = distance_input(id).unwrap_or_else(|| panic!("unknown distance case {id}"));
        let ours = geogenius::geom::geodesic::distance_to_m(&input.geom, input.lon, input.lat);
        if input.sliver {
            println!("{id}: library {ours}, PostGIS {postgis}");
            let expected = input.stated.expect("sliver case has a stated answer");
            assert!((ours - expected).abs() <= 1.0, "{id}: {ours} vs {expected}");
        } else {
            let tol = 1.0_f64.max(postgis.abs() * 0.00001);
            assert!((ours - postgis).abs() <= tol, "{id}: {ours} vs {postgis}");
        }
    }
}

#[test]
fn area_matches_postgis() {
    let recorded = load("area.json");
    for case in recorded.as_array().unwrap() {
        let id = case["id"].as_str().unwrap();
        let postgis = case["area_m2"].as_f64().unwrap();
        let geom = area_input(id).unwrap_or_else(|| panic!("unknown area case {id}"));
        let ours = geogenius::geom::geodesic::area_m2(&geom);
        assert!(
            (ours - postgis).abs() <= postgis.abs() * 1e-6,
            "{id}: {ours} vs {postgis}"
        );
    }
}

fn rect_poly(min_x: f64, min_y: f64, max_x: f64, max_y: f64) -> MultiPolygon<f64> {
    polygon(
        &[
            [min_x, min_y],
            [max_x, min_y],
            [max_x, max_y],
            [min_x, max_y],
            [min_x, min_y],
        ],
        &[],
    )
}

fn intersection_input(id: &str) -> Option<(MultiPolygon<f64>, MultiPolygon<f64>, bool)> {
    let known = match id {
        "covered-example" => Some((
            polygon(
                &[
                    [-11.0, 30.0],
                    [11.0, 30.0],
                    [11.0, 45.0],
                    [0.0, 45.0],
                    [-11.0, 45.0],
                    [-11.0, 30.0],
                ],
                &[],
            ),
            polygon(
                &[
                    [-10.0, 40.0],
                    [10.0, 40.0],
                    [10.0, 45.0],
                    [-10.0, 45.0],
                    [-10.0, 40.0],
                ],
                &[],
            ),
            true,
        )),
        "half-overlap" => Some((
            rect_poly(0.0, 0.0, 2.0, 1.0),
            rect_poly(1.0, 0.0, 3.0, 1.0),
            false,
        )),
        "exact-touch" => Some((
            rect_poly(0.0, 0.0, 1.0, 1.0),
            rect_poly(1.0, 0.0, 2.0, 1.0),
            false,
        )),
        "contained" => Some((
            rect_poly(0.0, 0.0, 4.0, 4.0),
            rect_poly(1.0, 1.0, 2.0, 2.0),
            false,
        )),
        "overlap-strip" => Some((
            rect_poly(0.0, 0.0, 1.0000000001164153, 1.0),
            rect_poly(1.0, 0.0, 2.0, 1.0),
            false,
        )),
        "gap" => Some((
            rect_poly(0.0, 0.0, 0.9999999998835847, 1.0),
            rect_poly(1.0, 0.0, 2.0, 1.0),
            false,
        )),
        "overlap-strip-wide" => Some((
            rect_poly(-59.0, 0.0, 1.0000000001164153, 1.0),
            rect_poly(1.0, 0.0, 2.0, 1.0),
            false,
        )),
        "exact-touch-wide" => Some((
            rect_poly(-59.0, 0.0, 1.0, 1.0),
            rect_poly(1.0, 0.0, 2.0, 1.0),
            false,
        )),
        "gap-wide" => Some((
            rect_poly(-59.0, 0.0, 0.9999999998835847, 1.0),
            rect_poly(1.0, 0.0, 2.0, 1.0),
            false,
        )),
        "overlap-strip-shifted" => Some((
            rect_poly(100.0, 45.0, 101.00000000011642, 46.0),
            rect_poly(101.0, 45.0, 102.0, 46.0),
            false,
        )),
        "exact-touch-shifted" => Some((
            rect_poly(100.0, 45.0, 101.0, 46.0),
            rect_poly(101.0, 45.0, 102.0, 46.0),
            false,
        )),
        "gap-shifted" => Some((
            rect_poly(100.0, 45.0, 100.99999999988358, 46.0),
            rect_poly(101.0, 45.0, 102.0, 46.0),
            false,
        )),
        _ => None,
    };
    if known.is_some() {
        return known;
    }
    let dx: f64 = id.strip_prefix("shift-")?.parse().ok()?;
    Some((
        rect_poly(dx, 0.0, dx + 2.0, 1.0),
        rect_poly(dx + 1.0, 0.0, dx + 3.0, 1.0),
        false,
    ))
}

#[test]
fn intersection_matches_postgis() {
    let recorded = load("intersection.json");
    for case in recorded.as_array().unwrap() {
        let id = case["id"].as_str().unwrap();
        let (parent, child, covered) =
            intersection_input(id).unwrap_or_else(|| panic!("unknown intersection case {id}"));
        let parent_area = geogenius::geom::geodesic::area_m2(&parent);
        let child_area = geogenius::geom::geodesic::area_m2(&child);
        let (measurement, _) =
            geogenius::geom::overlay::measure_pair(&parent, parent_area, &child, child_area);
        let postgis_area = case["intersection_area_m2"].as_f64();
        if covered {
            let measurement = measurement.expect(id);
            println!(
                "{id}: library coverage {}, PostGIS coverage {:?}, relate {}",
                measurement.child_coverage,
                case["child_coverage"].as_f64(),
                case["relate"]
            );
            assert_eq!(measurement.relation_type.as_str(), "contains");
            assert_eq!(measurement.child_coverage, 1.0);
            continue;
        }
        let postgis_area = postgis_area.unwrap_or(0.0);
        if postgis_area == 0.0 {
            assert!(measurement.is_none(), "{id}");
            continue;
        }
        let measurement = measurement.unwrap_or_else(|| panic!("{id} expected a relation"));
        let area_tol = 1.0_f64.max(postgis_area.abs() * 1e-6);
        assert!(
            (measurement.intersection_area_m2 - postgis_area).abs() <= area_tol,
            "{id} area"
        );
        if let Some(parent_coverage) = case["parent_coverage"].as_f64() {
            let tol = 1e-6_f64.max(1.0 / parent_area);
            assert!(
                (measurement.parent_coverage - parent_coverage).abs() <= tol,
                "{id} parent coverage"
            );
        }
        if let Some(child_coverage) = case["child_coverage"].as_f64() {
            let tol = 1e-6_f64.max(1.0 / child_area);
            assert!(
                (measurement.child_coverage - child_coverage).abs() <= tol,
                "{id} child coverage"
            );
            if !geogenius::geom::overlay::near_threshold(measurement.child_coverage)
                && measurement.intersection_area_m2 >= 1.0
            {
                let expected = geogenius::geom::overlay::classify(child_coverage);
                assert_eq!(measurement.relation_type, expected, "{id} class");
            }
        }
    }
}

#[test]
fn covers_matches_postgis() {
    let recorded = load("covers.json");
    let square = MultiPolygon(vec![Polygon::new(
        LineString(vec![
            Coord { x: 0.0, y: 0.0 },
            Coord { x: 2.0, y: 0.0 },
            Coord { x: 2.0, y: 2.0 },
            Coord { x: 0.0, y: 2.0 },
            Coord { x: 0.0, y: 0.0 },
        ]),
        Vec::new(),
    )]);
    for case in recorded.as_array().unwrap() {
        let id = case["id"].as_str().unwrap();
        let rest = id.strip_prefix("grid-").unwrap();
        let (lon, lat) = rest.split_once('-').unwrap();
        let lon: f64 = lon.parse::<f64>().unwrap() * 0.5;
        let lat: f64 = lat.parse::<f64>().unwrap() * 0.5;
        let expected = case["covers"].as_bool().unwrap();
        assert_eq!(covers_point(&square, lon, lat), expected, "{id}");
    }
}

#[test]
fn similarity_matches_postgis() {
    let recorded = load("similarity.json");
    for case in recorded["cases"].as_array().unwrap() {
        let id = case["id"].as_str().unwrap();
        let a = case["a"].as_str().unwrap();
        let b = case["b"].as_str().unwrap();
        let postgis = case["similarity"].as_f64().unwrap();
        let ours = geogenius::trigram::similarity(a, b);
        let differs = (ours - postgis).abs() > 1e-6;
        if case["tag"].as_str() == Some("non_ascii") {
            if differs {
                println!("{id}: {a:?} vs {b:?}: library {ours}, PostGIS {postgis}");
            }
        } else {
            assert!(!differs, "{id}: {ours} vs {postgis}");
        }
    }
}

#[test]
fn display_matches_postgis() {
    let recorded = load("display.json");
    let inputs = [
        (
            "self_touching",
            vec![
                (-122.2896171, 47.6280851),
                (-122.2896177, 47.6279214),
                (-122.2896177, 47.6279215),
                (-122.2868289, 47.6298175),
                (-122.2896171, 47.6280851),
            ],
        ),
        (
            "collapsing",
            vec![
                (-122.2896177, 47.6279215),
                (-122.28961769963256, 47.627921500249805),
                (-122.2896177, 47.6279214),
                (-122.2896177, 47.6279215),
            ],
        ),
    ];
    for case in recorded.as_array().unwrap() {
        let id = case["id"].as_str().unwrap();
        let points = inputs
            .iter()
            .find(|(name, _)| *name == id)
            .unwrap()
            .1
            .clone();
        let input = Geometry::Polygon(Polygon::new(
            LineString(points.iter().map(|(x, y)| Coord { x: *x, y: *y }).collect()),
            Vec::new(),
        ));
        let accepted = accept(&input).unwrap();
        assert!(accepted.display.is_valid());
        let postgis = polygon_wkt(case["display"]["wkt"].as_str().unwrap());
        assert!(postgis.is_valid());
        let distance = accepted.display.hausdorff_distance(&postgis);
        // `round6` and `ST_QuantizeCoordinates(.., 6)` each move a coordinate by up to 5e-7, in
        // different directions, so the two can be 1e-6 apart on each axis.
        assert!(
            distance <= std::f64::consts::SQRT_2 * 1e-6,
            "{id} Hausdorff {distance}"
        );
        assert_eq!(
            accepted.display_fell_back,
            case["display"]["fell_back"].as_bool().unwrap(),
            "{id} fallback"
        );
    }
}

fn polygon_wkt(wkt: &str) -> MultiPolygon<f64> {
    let body = wkt
        .trim()
        .strip_prefix("POLYGON")
        .or_else(|| wkt.trim().strip_prefix("MULTIPOLYGON"))
        .unwrap_or(wkt);
    let mut polygons = Vec::new();
    for polygon in body.split(")),((") {
        let cleaned = polygon.replace(['(', ')'], "");
        let mut rings = Vec::new();
        for ring in cleaned.split("),(") {
            let coords = ring
                .split(',')
                .filter(|part| !part.trim().is_empty())
                .map(|pair| {
                    let mut nums = pair.split_whitespace();
                    Coord {
                        x: nums.next().unwrap().parse().unwrap(),
                        y: nums.next().unwrap().parse().unwrap(),
                    }
                })
                .collect();
            rings.push(LineString(coords));
        }
        let mut rings = rings.into_iter();
        let exterior = rings.next().unwrap();
        polygons.push(Polygon::new(exterior, rings.collect()));
    }
    MultiPolygon(polygons)
}

trait Valid {
    fn is_valid(&self) -> bool;
}

impl Valid for MultiPolygon<f64> {
    fn is_valid(&self) -> bool {
        geo::Validation::is_valid(self)
    }
}
