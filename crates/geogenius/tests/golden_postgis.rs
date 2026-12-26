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

#[test]
fn intersection_matches_postgis() {
    require_recorded("intersection.json");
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
    require_recorded("similarity.json");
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
        assert!(distance <= 1e-6, "{id} Hausdorff {distance}");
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
