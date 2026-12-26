//! Deterministic synthetic national shapes. Not real boundaries.

use crate::writer::{
    AreaInput, AreaTypeDecl, AuthorityDecl, BoundaryInput, SourceInput, SourceRef,
};
use geo_types::{Coord, LineString, MultiPolygon, Polygon};

const PAIRS: &[(&str, &str)] = &[
    ("01", "AL"),
    ("02", "AK"),
    ("04", "AZ"),
    ("05", "AR"),
    ("06", "CA"),
    ("08", "CO"),
    ("09", "CT"),
    ("10", "DE"),
    ("11", "DC"),
    ("12", "FL"),
    ("13", "GA"),
    ("15", "HI"),
    ("16", "ID"),
    ("17", "IL"),
    ("18", "IN"),
    ("19", "IA"),
    ("20", "KS"),
    ("21", "KY"),
    ("22", "LA"),
    ("23", "ME"),
    ("24", "MD"),
    ("25", "MA"),
    ("26", "MI"),
    ("27", "MN"),
    ("28", "MS"),
    ("29", "MO"),
    ("30", "MT"),
    ("31", "NE"),
    ("32", "NV"),
    ("33", "NH"),
    ("34", "NJ"),
    ("35", "NM"),
    ("36", "NY"),
    ("37", "NC"),
    ("38", "ND"),
    ("39", "OH"),
    ("40", "OK"),
    ("41", "OR"),
    ("42", "PA"),
    ("44", "RI"),
    ("45", "SC"),
    ("46", "SD"),
    ("47", "TN"),
    ("48", "TX"),
    ("49", "UT"),
    ("50", "VT"),
    ("51", "VA"),
    ("53", "WA"),
    ("54", "WV"),
    ("55", "WI"),
    ("56", "WY"),
    ("60", "AS"),
    ("66", "GU"),
    ("69", "MP"),
    ("72", "PR"),
    ("78", "VI"),
];

/// One generated feature.
#[derive(Clone, Debug)]
pub struct Feature {
    pub state_fips: String,
    pub usps: String,
    pub code: String,
    pub name: String,
    pub geometry: MultiPolygon<f64>,
}

/// One layer of features.
#[derive(Clone, Debug)]
pub struct Layer {
    pub name: &'static str,
    pub rank: i32,
    pub features: Vec<Feature>,
}

/// A synthetic national catalog.
#[derive(Clone, Debug)]
pub struct National {
    pub layers: Vec<Layer>,
}

impl National {
    /// Areas and boundaries in layer order.
    pub fn areas(&self) -> Vec<(AreaInput, BoundaryInput)> {
        let mut rows = Vec::new();
        for layer in &self.layers {
            for feature in &layer.features {
                rows.push((
                    AreaInput {
                        authority_key: "census".into(),
                        area_type_key: layer.name.into(),
                        code: feature.code.clone(),
                        centroid: None,
                        attributes: serde_json::Map::new(),
                    },
                    BoundaryInput {
                        area_key: format!("census:{}:{}", layer.name, feature.code),
                        geometry: geo_types::Geometry::MultiPolygon(feature.geometry.clone()),
                        source: SourceRef {
                            source_key: "synthetic:national".into(),
                            release_key: "v1".into(),
                        },
                        valid_from: None,
                        valid_to: None,
                        source_properties: serde_json::Map::new(),
                    },
                ));
            }
        }
        rows
    }

    /// Authority and area-type declarations.
    pub fn declarations(&self) -> (Vec<AuthorityDecl>, Vec<AreaTypeDecl>) {
        let types = self
            .layers
            .iter()
            .map(|layer| AreaTypeDecl {
                key: layer.name.into(),
                rank: layer.rank,
                requires_geometry: Some(true),
            })
            .collect();
        (
            vec![AuthorityDecl {
                key: "census".into(),
                name: "Census".into(),
            }],
            types,
        )
    }

    /// The synthetic source every boundary names.
    pub fn source(&self) -> SourceInput {
        SourceInput {
            source_key: "synthetic:national".into(),
            provider: "synthetic".into(),
            license: "synthetic".into(),
            attribution: None,
            release_key: "v1".into(),
            source_date: None,
            artifacts: vec![],
        }
    }
}

/// Build the synthetic catalog. `scale` is in `(0, 1]`.
pub fn national(scale: f64, seed: u64) -> National {
    let mut rng = Rng(seed | 1);
    let states_n = state_count(scale);
    let counties_n = scaled(3235, scale);
    let places_n = scaled(19733, scale);
    let cdps_n = scaled(12896, scale);
    let zctas_n = scaled(33791, scale);
    let edge_verts = edge_vertices(scale);

    let cols = (states_n as f64).sqrt().ceil() as usize;
    let rows = states_n.div_ceil(cols);
    let lon0 = -125.0;
    let lon1 = -67.0;
    let lat0 = 25.0;
    let lat1 = 49.0;
    let dlon = (lon1 - lon0) / cols as f64;
    let dlat = (lat1 - lat0) / rows as f64;

    let mut vertical = vec![Vec::new(); (cols + 1) * rows];
    let mut horizontal = vec![Vec::new(); cols * (rows + 1)];
    for row in 0..rows {
        for col in 0..=cols {
            let x = lon0 + col as f64 * dlon;
            let y0 = lat0 + row as f64 * dlat;
            let y1 = y0 + dlat;
            vertical[row * (cols + 1) + col] =
                jag_line(&mut rng, (x, y0), (x, y1), edge_verts, dlon);
        }
    }
    for row in 0..=rows {
        for col in 0..cols {
            let y = lat0 + row as f64 * dlat;
            let x0 = lon0 + col as f64 * dlon;
            let x1 = x0 + dlon;
            horizontal[row * cols + col] = jag_line(&mut rng, (x0, y), (x1, y), edge_verts, dlat);
        }
    }

    let mut states = Vec::new();
    let mut state_boxes = Vec::new();
    for (index, (fips, usps)) in PAIRS.iter().enumerate().take(states_n) {
        let row = index / cols;
        let col = index % cols;
        let ring = cell_ring(
            &horizontal[row * cols + col],
            &vertical[row * (cols + 1) + col + 1],
            &horizontal[(row + 1) * cols + col],
            &vertical[row * (cols + 1) + col],
        );
        states.push(Feature {
            state_fips: (*fips).into(),
            usps: (*usps).into(),
            code: (*usps).into(),
            name: format!("State {usps}"),
            geometry: MultiPolygon(vec![Polygon::new(LineString(ring), Vec::new())]),
        });
        state_boxes.push((
            fips.to_string(),
            usps.to_string(),
            lon0 + col as f64 * dlon,
            lat0 + row as f64 * dlat,
            lon0 + (col + 1) as f64 * dlon,
            lat0 + (row + 1) as f64 * dlat,
        ));
    }

    let counties = tile_layer(
        &mut rng,
        &state_boxes,
        &states,
        counties_n,
        "county",
        3,
        false,
    );
    let places = scatter_layer(&mut rng, &state_boxes, &counties, places_n, "place", 10_000);
    let cdps = scatter_layer(&mut rng, &state_boxes, &counties, cdps_n, "cdp", 50_000);
    let zctas = tile_layer(&mut rng, &state_boxes, &states, zctas_n, "zcta", 0, true);

    National {
        layers: vec![
            Layer {
                name: "state",
                rank: 10,
                features: states,
            },
            Layer {
                name: "county",
                rank: 20,
                features: counties,
            },
            Layer {
                name: "place",
                rank: 30,
                features: places,
            },
            Layer {
                name: "cdp",
                rank: 31,
                features: cdps,
            },
            Layer {
                name: "zcta",
                rank: 40,
                features: zctas,
            },
        ],
    }
}

fn state_count(scale: f64) -> usize {
    if scale >= 0.1 {
        56
    } else {
        ((560.0 * scale).round() as usize).max(1)
    }
}

fn scaled(count: usize, scale: f64) -> usize {
    ((count as f64 * scale).round() as usize).max(1)
}

fn edge_vertices(scale: f64) -> usize {
    ((8_000.0 * scale).round() as usize).clamp(4, 25_000)
}

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn unit(&mut self) -> f64 {
        (self.next() >> 11) as f64 / ((1u64 << 53) as f64)
    }
}

fn jag_line(
    rng: &mut Rng,
    start: (f64, f64),
    end: (f64, f64),
    verts: usize,
    span: f64,
) -> Vec<Coord<f64>> {
    let mut coords = Vec::with_capacity(verts + 1);
    coords.push(Coord {
        x: start.0,
        y: start.1,
    });
    let dx = end.0 - start.0;
    let dy = end.1 - start.1;
    let len = (dx * dx + dy * dy).sqrt().max(1e-12);
    let nx = -dy / len;
    let ny = dx / len;
    let amp = span * 0.01;
    for i in 1..verts {
        let t = i as f64 / verts as f64;
        let offset = if i == 1 || i + 1 == verts {
            0.0
        } else {
            (rng.unit() - 0.5) * 2.0 * amp
        };
        coords.push(Coord {
            x: start.0 + dx * t + nx * offset,
            y: start.1 + dy * t + ny * offset,
        });
    }
    coords.push(Coord { x: end.0, y: end.1 });
    coords
}

fn cell_ring(
    south: &[Coord<f64>],
    east: &[Coord<f64>],
    north: &[Coord<f64>],
    west: &[Coord<f64>],
) -> Vec<Coord<f64>> {
    let mut ring = Vec::new();
    ring.extend_from_slice(south);
    ring.extend(east.iter().skip(1).copied());
    ring.extend(north.iter().rev().skip(1).copied());
    ring.extend(west.iter().rev().skip(1).copied());
    if ring.first() != ring.last() {
        ring.push(ring[0]);
    }
    ring
}

fn tile_layer(
    rng: &mut Rng,
    states: &[(String, String, f64, f64, f64, f64)],
    state_features: &[Feature],
    total: usize,
    prefix: &str,
    digits: usize,
    zcta: bool,
) -> Vec<Feature> {
    let mut features = Vec::new();
    let mut remaining = total;
    for (index, state) in states.iter().enumerate() {
        let left = states.len() - index;
        let take = remaining.div_ceil(left).min(remaining);
        remaining -= take;
        let cols = (take as f64).sqrt().ceil() as usize;
        let rows = take.div_ceil(cols.max(1));
        let dlon = (state.4 - state.2) / cols.max(1) as f64;
        let dlat = (state.5 - state.3) / rows.max(1) as f64;
        let shift = if zcta { dlon.min(dlat) * 0.15 } else { 0.0 };
        for n in 0..take {
            let row = n / cols.max(1);
            let col = n % cols.max(1);
            let min_x = state.2 + col as f64 * dlon + shift;
            let min_y = state.3 + row as f64 * dlat + shift;
            let max_x = if col + 1 == cols {
                state.4 - shift
            } else {
                state.2 + (col + 1) as f64 * dlon + shift
            };
            let max_y = if row + 1 == rows {
                state.5 - shift
            } else {
                state.3 + (row + 1) as f64 * dlat + shift
            };
            let rect = MultiPolygon(vec![Polygon::new(
                LineString(rect_ring(min_x, min_y, max_x, max_y)),
                Vec::new(),
            )]);
            let geometry = if zcta {
                rect
            } else {
                let clipped =
                    crate::geom::overlay::intersection(&state_features[index].geometry, &rect);
                if clipped.0.is_empty() { rect } else { clipped }
            };
            let code = if zcta {
                format!("{:05}", 10_000 + features.len())
            } else {
                format!("{}{:0width$}", state.0, n + 1, width = digits)
            };
            features.push(Feature {
                state_fips: state.0.clone(),
                usps: state.1.clone(),
                code,
                name: format!("{prefix} {}", features.len() + 1),
                geometry,
            });
        }
    }
    let _ = rng;
    features
}

fn scatter_layer(
    rng: &mut Rng,
    states: &[(String, String, f64, f64, f64, f64)],
    counties: &[Feature],
    total: usize,
    prefix: &str,
    code_base: usize,
) -> Vec<Feature> {
    let mut features = Vec::new();
    for n in 0..total {
        let state = &states[n % states.len()];
        let county = counties
            .iter()
            .find(|county| county.state_fips == state.0)
            .unwrap_or(&counties[0]);
        let bbox = polygon_bbox(&county.geometry);
        let mode = n % 10;
        let (min_x, min_y, max_x, max_y) = if mode < 7 {
            inset(bbox, 0.2)
        } else if mode < 8 {
            (bbox.0, bbox.1, bbox.0 + (bbox.2 - bbox.0) * 0.4, bbox.3)
        } else {
            let mid = (bbox.0 + bbox.2) / 2.0;
            (
                mid - (bbox.2 - bbox.0) * 0.2,
                bbox.1 + 0.05,
                mid + (bbox.2 - bbox.0) * 0.3,
                bbox.3 - 0.05,
            )
        };
        let verts = 20 + (rng.next() as usize % 381);
        let ring = dense_ring(min_x, min_y, max_x, max_y, verts);
        features.push(Feature {
            state_fips: state.0.clone(),
            usps: state.1.clone(),
            code: format!("{}{:05}", state.0, code_base + n),
            name: format!("{prefix} {n}"),
            geometry: MultiPolygon(vec![Polygon::new(LineString(ring), Vec::new())]),
        });
    }
    features
}

fn polygon_bbox(geom: &MultiPolygon<f64>) -> (f64, f64, f64, f64) {
    let mut min_x = f64::INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    for polygon in &geom.0 {
        for coord in &polygon.exterior().0 {
            min_x = min_x.min(coord.x);
            min_y = min_y.min(coord.y);
            max_x = max_x.max(coord.x);
            max_y = max_y.max(coord.y);
        }
    }
    (min_x, min_y, max_x, max_y)
}

fn inset(bbox: (f64, f64, f64, f64), fraction: f64) -> (f64, f64, f64, f64) {
    let dx = (bbox.2 - bbox.0) * fraction;
    let dy = (bbox.3 - bbox.1) * fraction;
    (bbox.0 + dx, bbox.1 + dy, bbox.2 - dx, bbox.3 - dy)
}

fn rect_ring(min_x: f64, min_y: f64, max_x: f64, max_y: f64) -> Vec<Coord<f64>> {
    vec![
        Coord { x: min_x, y: min_y },
        Coord { x: max_x, y: min_y },
        Coord { x: max_x, y: max_y },
        Coord { x: min_x, y: max_y },
        Coord { x: min_x, y: min_y },
    ]
}

fn dense_ring(min_x: f64, min_y: f64, max_x: f64, max_y: f64, verts: usize) -> Vec<Coord<f64>> {
    let steps = (verts / 4).max(2);
    let mut coords = Vec::new();
    for i in 0..steps {
        let t = i as f64 / steps as f64;
        coords.push(Coord {
            x: min_x + (max_x - min_x) * t,
            y: min_y,
        });
    }
    for i in 0..steps {
        let t = i as f64 / steps as f64;
        coords.push(Coord {
            x: max_x,
            y: min_y + (max_y - min_y) * t,
        });
    }
    for i in 0..steps {
        let t = i as f64 / steps as f64;
        coords.push(Coord {
            x: max_x - (max_x - min_x) * t,
            y: max_y,
        });
    }
    for i in 0..steps {
        let t = i as f64 / steps as f64;
        coords.push(Coord {
            x: min_x,
            y: max_y - (max_y - min_y) * t,
        });
    }
    coords.push(coords[0]);
    coords
}
