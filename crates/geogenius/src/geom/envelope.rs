//! Planar boxes, geographic edge boxes and radius boxes.

use geo_types::MultiPolygon;
use geographiclib_rs::{DirectGeodesic, Geodesic, InverseGeodesic};

/// Axis-aligned box in degrees.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BBox {
    pub min_x: f64,
    pub min_y: f64,
    pub max_x: f64,
    pub max_y: f64,
}

impl BBox {
    pub fn contains_point(&self, lon: f64, lat: f64) -> bool {
        lon >= self.min_x && lon <= self.max_x && lat >= self.min_y && lat <= self.max_y
    }

    pub fn intersects(&self, other: &BBox) -> bool {
        self.min_x <= other.max_x
            && self.max_x >= other.min_x
            && self.min_y <= other.max_y
            && self.max_y >= other.min_y
    }

    fn union(self, other: BBox) -> BBox {
        BBox {
            min_x: self.min_x.min(other.min_x),
            min_y: self.min_y.min(other.min_y),
            max_x: self.max_x.max(other.max_x),
            max_y: self.max_y.max(other.max_y),
        }
    }
}

/// Padding added on every side of a stored envelope, in degrees.
pub const ENVELOPE_PAD_DEG: f64 = 1e-9;

/// Planar bounding box of every coordinate.
pub fn planar_bbox(geom: &MultiPolygon<f64>) -> BBox {
    let mut bbox = BBox {
        min_x: f64::INFINITY,
        min_y: f64::INFINITY,
        max_x: f64::NEG_INFINITY,
        max_y: f64::NEG_INFINITY,
    };
    for polygon in &geom.0 {
        for ring in std::iter::once(polygon.exterior()).chain(polygon.interiors()) {
            for coord in &ring.0 {
                bbox.min_x = bbox.min_x.min(coord.x);
                bbox.max_x = bbox.max_x.max(coord.x);
                bbox.min_y = bbox.min_y.min(coord.y);
                bbox.max_y = bbox.max_y.max(coord.y);
            }
        }
    }
    bbox
}

/// Unpadded box of one edge, following spec 8.3.
pub fn edge_box(a: (f64, f64), b: (f64, f64)) -> BBox {
    let delta = (b.0 - a.0).abs();
    let pole = a.1.abs() == 90.0 || b.1.abs() == 90.0;
    if pole || (delta - 180.0).abs() < 1e-12 {
        let mut min_y = a.1.min(b.1);
        let mut max_y = a.1.max(b.1);
        if a.1 + b.1 > 0.0 {
            max_y = 90.0;
        }
        if a.1 + b.1 < 0.0 {
            min_y = -90.0;
        }
        if a.1 + b.1 == 0.0 {
            min_y = -90.0;
            max_y = 90.0;
        }
        return BBox {
            min_x: -180.0,
            min_y,
            max_x: 180.0,
            max_y,
        };
    }
    if delta > 180.0 {
        let shifted_b = if b.0 < a.0 { b.0 + 360.0 } else { b.0 - 360.0 };
        let mut boxed = edge_box_short(a, (shifted_b, b.1));
        boxed.min_x = -180.0;
        boxed.max_x = 180.0;
        return boxed;
    }
    edge_box_short(a, b)
}

fn edge_box_short(a: (f64, f64), b: (f64, f64)) -> BBox {
    let mut bbox = BBox {
        min_x: a.0.min(b.0),
        min_y: a.1.min(b.1),
        max_x: a.0.max(b.0),
        max_y: a.1.max(b.1),
    };
    if let Some((lon, lat)) = extreme_latitude(a, b) {
        let mut lon = lon;
        if lon < bbox.min_x - 1e-9 {
            lon += 360.0;
        }
        if lon > bbox.max_x + 1e-9 {
            lon -= 360.0;
        }
        if longitude_between(lon, bbox.min_x, bbox.max_x) {
            bbox.min_y = bbox.min_y.min(lat);
            bbox.max_y = bbox.max_y.max(lat);
        }
    }
    bbox
}

fn longitude_between(lon: f64, min_x: f64, max_x: f64) -> bool {
    lon >= min_x - 1e-9 && lon <= max_x + 1e-9
}

fn normalize_lon(lon: f64) -> f64 {
    let mut lon = lon;
    while lon > 180.0 {
        lon -= 360.0;
    }
    while lon < -180.0 {
        lon += 360.0;
    }
    lon
}

fn unit(lon: f64, lat: f64) -> [f64; 3] {
    let lon = lon.to_radians();
    let lat = lat.to_radians();
    [lat.cos() * lon.cos(), lat.cos() * lon.sin(), lat.sin()]
}

fn extreme_latitude(a: (f64, f64), b: (f64, f64)) -> Option<(f64, f64)> {
    let ua = unit(a.0, a.1);
    let ub = unit(b.0, b.1);
    let normal = [
        ua[1] * ub[2] - ua[2] * ub[1],
        ua[2] * ub[0] - ua[0] * ub[2],
        ua[0] * ub[1] - ua[1] * ub[0],
    ];
    let horiz = (normal[0] * normal[0] + normal[1] * normal[1]).sqrt();
    if horiz < 1e-15 {
        return None;
    }
    // Highest point on the great circle: normalize(-nz*nx, -nz*ny, nx^2+ny^2).
    let px = -normal[2] * normal[0];
    let py = -normal[2] * normal[1];
    let pz = normal[0] * normal[0] + normal[1] * normal[1];
    let norm = (px * px + py * py + pz * pz).sqrt();
    let lat = (pz / norm).asin().to_degrees();
    let lon = (py / norm).atan2(px / norm).to_degrees();
    if on_short_arc(a, b, (lon, lat)) {
        Some((lon, lat))
    } else {
        let lat = -lat;
        let lon = normalize_lon(lon + 180.0);
        if on_short_arc(a, b, (lon, lat)) {
            Some((lon, lat))
        } else {
            None
        }
    }
}

fn on_short_arc(a: (f64, f64), b: (f64, f64), p: (f64, f64)) -> bool {
    let ua = unit(a.0, a.1);
    let ub = unit(b.0, b.1);
    let up = unit(p.0, p.1);
    let ab = angle(ua, ub);
    let ap = angle(ua, up);
    let pb = angle(up, ub);
    (ap + pb - ab).abs() < 1e-6
}

fn angle(a: [f64; 3], b: [f64; 3]) -> f64 {
    (a[0] * b[0] + a[1] * b[1] + a[2] * b[2])
        .clamp(-1.0, 1.0)
        .acos()
}

/// Union of every edge box, padded and clamped.
pub fn geographic_envelope(geom: &MultiPolygon<f64>) -> BBox {
    let mut bbox: Option<BBox> = None;
    for polygon in &geom.0 {
        for ring in std::iter::once(polygon.exterior()).chain(polygon.interiors()) {
            for edge in ring.lines() {
                let boxed = edge_box((edge.start.x, edge.start.y), (edge.end.x, edge.end.y));
                bbox = Some(match bbox {
                    Some(current) => current.union(boxed),
                    None => boxed,
                });
            }
        }
    }
    let mut bbox = bbox.unwrap_or(BBox {
        min_x: 0.0,
        min_y: 0.0,
        max_x: 0.0,
        max_y: 0.0,
    });
    bbox.min_x = (bbox.min_x - ENVELOPE_PAD_DEG).max(-180.0);
    bbox.max_x = (bbox.max_x + ENVELOPE_PAD_DEG).min(180.0);
    bbox.min_y = (bbox.min_y - ENVELOPE_PAD_DEG).max(-90.0);
    bbox.max_y = (bbox.max_y + ENVELOPE_PAD_DEG).min(90.0);
    bbox
}

/// Boxes covering the geodesic circle. Two boxes when the circle crosses ±180.
pub fn radius_boxes(lon: f64, lat: f64, radius_m: f64) -> Vec<BBox> {
    let geodesic = Geodesic::wgs84();
    // The rim is sampled at whole degrees, so its widest longitude can fall half a degree
    // between two samples. Samples of a circle wider by 1 / cos(0.5 degrees) reach past it;
    // a whole degree leaves room for the ellipsoid.
    let radius_m = radius_m / 1f64.to_radians().cos();
    let mut points = vec![(lon, lat)];
    let to_north: f64 = geodesic.inverse(lat, lon, 90.0, lon);
    let to_south: f64 = geodesic.inverse(lat, lon, -90.0, lon);
    let mut reaches_pole = lat.abs() >= 90.0 || to_north <= radius_m || to_south <= radius_m;
    for step in 0..360 {
        let (dest_lat, dest_lon): (f64, f64) = geodesic.direct(lat, lon, step as f64, radius_m);
        if dest_lat.abs() >= 90.0 - 1e-9 {
            reaches_pole = true;
        }
        points.push((dest_lon, dest_lat));
    }
    let max_y = points.iter().map(|p| p.1).fold(f64::NEG_INFINITY, f64::max);
    let min_y = points.iter().map(|p| p.1).fold(f64::INFINITY, f64::min);
    if reaches_pole || max_y >= 90.0 || min_y <= -90.0 {
        return vec![BBox {
            min_x: -180.0,
            min_y: if to_south <= radius_m || min_y <= -90.0 {
                -90.0
            } else {
                min_y
            },
            max_x: 180.0,
            max_y: if to_north <= radius_m || max_y >= 90.0 {
                90.0
            } else {
                max_y
            },
        }];
    }
    let mut unwrapped: Vec<f64> = points
        .iter()
        .map(|p| {
            let mut delta = p.0 - lon;
            while delta > 180.0 {
                delta -= 360.0;
            }
            while delta < -180.0 {
                delta += 360.0;
            }
            lon + delta
        })
        .collect();
    unwrapped.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let min_u = unwrapped[0];
    let max_u = *unwrapped.last().unwrap();
    if min_u >= -180.0 && max_u <= 180.0 {
        return vec![BBox {
            min_x: min_u,
            min_y,
            max_x: max_u,
            max_y,
        }];
    }
    if max_u > 180.0 {
        vec![
            BBox {
                min_x: min_u,
                min_y,
                max_x: 180.0,
                max_y,
            },
            BBox {
                min_x: -180.0,
                min_y,
                max_x: max_u - 360.0,
                max_y,
            },
        ]
    } else {
        vec![
            BBox {
                min_x: -180.0,
                min_y,
                max_x: max_u,
                max_y,
            },
            BBox {
                min_x: min_u + 360.0,
                min_y,
                max_x: 180.0,
                max_y,
            },
        ]
    }
}
