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
///
/// States, counties and ZCTAs are jagged tilings: neighbours share every border vertex,
/// and tiles on a state's edge reuse that state's own border vertices. Places and CDPs
/// are spread evenly over the counties of each state.
pub fn national(scale: f64, seed: u64) -> National {
    let mut rng = Rng(seed | 1);
    let states_n = state_count(scale);
    let cols = (states_n as f64).sqrt().ceil() as usize;
    let rows = states_n.div_ceil(cols);
    let (lon0, lon1, lat0, lat1) = (-125.0, -67.0, 25.0, 49.0);
    let xs: Vec<f64> = (0..=cols)
        .map(|col| lon0 + (lon1 - lon0) * col as f64 / cols as f64)
        .collect();
    let ys: Vec<f64> = (0..=rows)
        .map(|row| lat0 + (lat1 - lat0) * row as f64 / rows as f64)
        .collect();
    let (dx, dy) = (xs[1] - xs[0], ys[1] - ys[0]);
    let amp = (dx * STATE_JAG, dy * STATE_JAG);

    let mut vertical = Vec::new();
    for row in 0..rows {
        for x in &xs {
            let steps = state_edge_steps(&mut rng, scale);
            vertical.push(jag_line(
                &mut rng,
                (*x, ys[row]),
                (*x, ys[row + 1]),
                steps,
                amp,
            ));
        }
    }
    let mut horizontal = Vec::new();
    for y in &ys {
        for col in 0..cols {
            let steps = state_edge_steps(&mut rng, scale);
            horizontal.push(jag_line(
                &mut rng,
                (xs[col], *y),
                (xs[col + 1], *y),
                steps,
                amp,
            ));
        }
    }

    let mut states = Vec::new();
    let mut cells = Vec::new();
    for (index, (fips, usps)) in PAIRS.iter().enumerate().take(states_n) {
        let (row, col) = (index / cols, index % cols);
        let cell = Cell {
            south: horizontal[row * cols + col].clone(),
            east: vertical[row * (cols + 1) + col + 1].clone(),
            north: horizontal[(row + 1) * cols + col].clone(),
            west: vertical[row * (cols + 1) + col].clone(),
            bbox: (xs[col], ys[row], xs[col + 1], ys[row + 1]),
        };
        states.push(Feature {
            state_fips: (*fips).into(),
            usps: (*usps).into(),
            code: (*usps).into(),
            name: format!("State {usps}"),
            geometry: cell.geometry(),
        });
        cells.push(cell);
    }

    let mut counties = Vec::new();
    let mut county_cells = Vec::new();
    let mut zctas = Vec::new();
    let county_counts = shares(scaled(3235, scale), states_n);
    let zcta_counts = shares(scaled(33791, scale), states_n);
    for (index, state) in states.iter().enumerate() {
        let tiles = tile(&mut rng, &cells[index], county_counts[index], COUNTY_STEPS);
        for (n, cell) in tiles.iter().enumerate() {
            counties.push(Feature {
                state_fips: state.state_fips.clone(),
                usps: state.usps.clone(),
                code: format!("{}{:03}", state.state_fips, n + 1),
                name: format!("county {}", counties.len() + 1),
                geometry: cell.geometry(),
            });
        }
        county_cells.push(tiles);
        for cell in tile(&mut rng, &cells[index], zcta_counts[index], ZCTA_STEPS) {
            zctas.push(Feature {
                state_fips: state.state_fips.clone(),
                usps: state.usps.clone(),
                code: format!("{:05}", 10_000 + zctas.len()),
                name: format!("zcta {}", zctas.len() + 1),
                geometry: cell.geometry(),
            });
        }
    }

    let places_n = scaled(19733, scale);
    let mut spots = scatter(
        &mut rng,
        &states,
        &county_cells,
        places_n + scaled(12896, scale),
    );
    let cdps = settlements("cdp", 50_000, spots.split_off(places_n));
    let places = settlements("place", 10_000, spots);

    let layer = |name, rank, features| Layer {
        name,
        rank,
        features,
    };
    National {
        layers: vec![
            layer("state", 10, states),
            layer("county", 20, counties),
            layer("place", 30, places),
            layer("cdp", 31, cdps),
            layer("zcta", 40, zctas),
        ],
    }
}

/// First displacement of a state border, as a share of the state's width or height.
const STATE_JAG: f64 = 0.005;
/// First displacement of an interior tile border, as a share of the tile's width or height.
const TILE_JAG: f64 = 0.01;
/// Steps along one interior border, lower bound and spread.
const COUNTY_STEPS: (usize, usize) = (100, 300);
const ZCTA_STEPS: (usize, usize) = (25, 75);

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

/// Split `total` over `parts` as evenly as possible.
fn shares(total: usize, parts: usize) -> Vec<usize> {
    (0..parts)
        .map(|index| total / parts + usize::from(index < total % parts))
        .collect()
}

/// 5,000 to 25,000 steps a side at full scale, so a state has 20,000 to 100,000 vertices.
fn state_edge_steps(rng: &mut Rng, scale: f64) -> usize {
    (((5_000 + rng.below(20_001)) as f64 * scale).round() as usize).max(8)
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

    fn below(&mut self, limit: usize) -> usize {
        (self.next() % limit as u64) as usize
    }
}

type Line = Vec<Coord<f64>>;

/// A jagged quadrilateral. South and north run west to east; west and east run south to north.
struct Cell {
    south: Line,
    east: Line,
    north: Line,
    west: Line,
    /// Nominal corners, before the borders were made jagged.
    bbox: (f64, f64, f64, f64),
}

impl Cell {
    fn geometry(&self) -> MultiPolygon<f64> {
        let mut ring = self.south.clone();
        ring.extend(self.east.iter().skip(1));
        ring.extend(self.north.iter().rev().skip(1));
        ring.extend(self.west.iter().rev().skip(1));
        polygon(ring)
    }
}

fn polygon(ring: Line) -> MultiPolygon<f64> {
    MultiPolygon(vec![Polygon::new(LineString(ring), Vec::new())])
}

/// A jagged line by midpoint displacement. A mostly vertical line is displaced in x only
/// and a mostly horizontal one in y only, so a line never crosses itself.
fn jag_line(
    rng: &mut Rng,
    start: (f64, f64),
    end: (f64, f64),
    steps: usize,
    amp: (f64, f64),
) -> Line {
    let (dx, dy) = (end.0 - start.0, end.1 - start.1);
    let vertical = dy.abs() > dx.abs();
    let mut offsets = vec![0.0; steps + 1];
    displace(rng, &mut offsets, if vertical { amp.0 } else { amp.1 });
    let mut line: Line = offsets
        .iter()
        .enumerate()
        .map(|(step, offset)| {
            let t = step as f64 / steps as f64;
            Coord {
                x: start.0 + dx * t + if vertical { *offset } else { 0.0 },
                y: start.1 + dy * t + if vertical { 0.0 } else { *offset },
            }
        })
        .collect();
    line[0] = start.into();
    line[steps] = end.into();
    line
}

fn displace(rng: &mut Rng, offsets: &mut [f64], amp: f64) {
    let last = offsets.len() - 1;
    if last < 2 {
        return;
    }
    let mid = last / 2;
    let share = mid as f64 / last as f64;
    offsets[mid] =
        offsets[0] * (1.0 - share) + offsets[last] * share + (rng.unit() * 2.0 - 1.0) * amp;
    displace(rng, &mut offsets[..=mid], amp / 2.0);
    displace(rng, &mut offsets[mid..], amp / 2.0);
}

/// Part `index` of a border cut into `parts` pieces at its own vertices.
fn piece(line: &Line, index: usize, parts: usize) -> Line {
    let at = |cut: usize| cut * (line.len() - 1) / parts;
    line[at(index)..=at(index + 1)].to_vec()
}

fn joined(mut lines: impl Iterator<Item = Line>) -> Line {
    let mut line = lines.next().unwrap_or_default();
    for next in lines {
        line.extend(next.into_iter().skip(1));
    }
    line
}

/// Tile a cell with exactly `count` cells that share borders vertex for vertex.
/// The last tile of a short last row takes the rest of that row.
fn tile(rng: &mut Rng, outer: &Cell, count: usize, steps: (usize, usize)) -> Vec<Cell> {
    if count == 0 {
        return Vec::new();
    }
    let cols = (count as f64).sqrt().ceil() as usize;
    let rows = count.div_ceil(cols);
    let (min_x, min_y, max_x, max_y) = outer.bbox;
    let (dx, dy) = ((max_x - min_x) / cols as f64, (max_y - min_y) / rows as f64);
    let amp = (dx * TILE_JAG, dy * TILE_JAG);
    let west: Vec<Line> = (0..rows).map(|row| piece(&outer.west, row, rows)).collect();
    let east: Vec<Line> = (0..rows).map(|row| piece(&outer.east, row, rows)).collect();
    let south: Vec<Line> = (0..cols)
        .map(|col| piece(&outer.south, col, cols))
        .collect();
    let north: Vec<Line> = (0..cols)
        .map(|col| piece(&outer.north, col, cols))
        .collect();
    let node = |row: usize, col: usize| -> (f64, f64) {
        if row == 0 && col < cols {
            south[col][0].x_y()
        } else if row == rows && col < cols {
            north[col][0].x_y()
        } else if col == 0 {
            west[row][0].x_y()
        } else if col == cols && row < rows {
            east[row][0].x_y()
        } else {
            (min_x + dx * col as f64, min_y + dy * row as f64)
        }
    };

    let mut horizontal = vec![south.clone()];
    for row in 1..rows {
        horizontal.push(
            (0..cols)
                .map(|col| {
                    let n = steps.0 + rng.below(steps.1 + 1);
                    jag_line(rng, node(row, col), node(row, col + 1), n, amp)
                })
                .collect(),
        );
    }
    horizontal.push(north.clone());

    let mut cells = Vec::with_capacity(count);
    for row in 0..rows {
        let here = (count - row * cols).min(cols);
        let mut left = west[row].clone();
        for col in 0..here {
            let end = if col + 1 == here { cols } else { col + 1 };
            let right = if end == cols {
                east[row].clone()
            } else {
                let n = steps.0 + rng.below(steps.1 + 1);
                jag_line(rng, node(row, end), node(row + 1, end), n, amp)
            };
            cells.push(Cell {
                south: joined(horizontal[row][col..end].iter().cloned()),
                north: joined(horizontal[row + 1][col..end].iter().cloned()),
                west: std::mem::replace(&mut left, right.clone()),
                east: right,
                bbox: (
                    min_x + dx * col as f64,
                    min_y + dy * row as f64,
                    min_x + dx * end as f64,
                    min_y + dy * (row + 1) as f64,
                ),
            });
        }
    }
    cells
}

/// A settlement: its state and its shape.
struct Spot {
    state_fips: String,
    usps: String,
    geometry: MultiPolygon<f64>,
}

/// Spread `total` settlements over every county. Of each ten, seven lie inside a county,
/// one shares part of the county's east border, and two straddle its north or south border.
fn scatter(rng: &mut Rng, states: &[Feature], counties: &[Vec<Cell>], total: usize) -> Vec<Spot> {
    let mut used: Vec<Vec<[usize; 3]>> = counties
        .iter()
        .map(|cells| vec![[0; 3]; cells.len()])
        .collect();
    (0..total)
        .map(|n| {
            let index = n % states.len();
            let round = n / states.len();
            let cells = &counties[index];
            let at = round % cells.len();
            let cell = &cells[at];
            let kind = [0, 0, 2, 0, 0, 1, 0, 0, 2, 0][(round / cells.len() + at + index) % 10];
            let slot = used[index][at][kind];
            used[index][at][kind] += 1;
            let (min_x, min_y, max_x, max_y) = cell.bbox;
            let (w, h) = (max_x - min_x, max_y - min_y);
            let verts = 20 + rng.below(381);
            let geometry = match kind {
                0 => {
                    let (col, row) = (slot % 4, slot / 4 % 4);
                    let x = min_x + w * (0.22 + 0.14 * (col as f64 + 0.5));
                    let y = min_y + h * (0.22 + 0.14 * (row as f64 + 0.5));
                    blob(rng, (x, y), (w * 0.06, h * 0.06), verts)
                }
                1 => border_strip(cell, slot % 4),
                _ => {
                    // The top row of a state straddles its south border instead, so that a
                    // settlement does not leave its state.
                    let state_top = states_top(cells);
                    let top = max_y >= state_top && min_y > cells[0].bbox.1;
                    let slot = 2 * (slot % 4) + usize::from(top);
                    let x = min_x + w * (0.1 + 0.08 * (slot as f64 + 0.5));
                    let y = if top { min_y } else { max_y };
                    blob(rng, (x, y), (w * 0.035, h * 0.12), verts)
                }
            };
            Spot {
                state_fips: states[index].state_fips.clone(),
                usps: states[index].usps.clone(),
                geometry,
            }
        })
        .collect()
}

fn states_top(cells: &[Cell]) -> f64 {
    cells[cells.len() - 1].bbox.3
}

fn settlements(name: &str, code_base: usize, spots: Vec<Spot>) -> Vec<Feature> {
    spots
        .into_iter()
        .enumerate()
        .map(|(n, spot)| Feature {
            code: format!("{}{:05}", spot.state_fips, code_base + n),
            state_fips: spot.state_fips,
            usps: spot.usps,
            name: format!("{name} {n}"),
            geometry: spot.geometry,
        })
        .collect()
}

/// A jagged ellipse. Every vertex is seen from the centre, so it never crosses itself.
fn blob(rng: &mut Rng, center: (f64, f64), radius: (f64, f64), verts: usize) -> MultiPolygon<f64> {
    let mut offsets = vec![0.0; verts];
    displace(rng, &mut offsets, 0.1);
    let mut ring: Line = offsets
        .iter()
        .enumerate()
        .map(|(n, offset)| {
            let angle = std::f64::consts::TAU * n as f64 / verts as f64;
            let reach = 0.8 + offset;
            Coord {
                x: center.0 + radius.0 * reach * angle.cos(),
                y: center.1 + radius.1 * reach * angle.sin(),
            }
        })
        .collect();
    ring.push(ring[0]);
    polygon(ring)
}

/// A settlement whose east side is a run of the county's own border vertices.
fn border_strip(cell: &Cell, slot: usize) -> MultiPolygon<f64> {
    let (min_x, _, max_x, _) = cell.bbox;
    let last = cell.east.len() - 1;
    let at = |share: f64| (last as f64 * share).round() as usize;
    let first = at(0.2 + 0.15 * slot as f64);
    let run = at(0.12).clamp(1, 300);
    let mut ring = cell.east[first..=first + run].to_vec();
    let inner = max_x - (max_x - min_x) * 0.18;
    let (south, north) = (ring[0], ring[run]);
    // 20 vertices or more in all, whatever the length of the run.
    for step in 0..=20 {
        let t = step as f64 / 20.0;
        ring.push(Coord {
            x: inner,
            y: north.y + (south.y - north.y) * t,
        });
    }
    ring.push(south);
    polygon(ring)
}
