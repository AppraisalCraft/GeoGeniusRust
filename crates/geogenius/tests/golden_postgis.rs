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

#[test]
fn distance_matches_postgis() {
    require_recorded("distance.json");
}

#[test]
fn area_matches_postgis() {
    require_recorded("area.json");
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
