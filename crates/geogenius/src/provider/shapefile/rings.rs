//! Which hole belongs to which exterior.

use geo::{BoundingRect, Intersects, PreparedGeometry, Relate};
use geo_types::{Coord, LineString, MultiPolygon, Polygon, Rect};

struct Ring {
    /// Without holes.
    filled: Polygon<f64>,
    bounds: Rect<f64>,
    area: f64,
    exterior: bool,
}

impl Ring {
    /// `None` for a ring without any area.
    fn new(points: Vec<(f64, f64)>) -> Result<Option<Ring>, String> {
        if points.iter().any(|(x, y)| !x.is_finite() || !y.is_finite()) {
            return Err("a coordinate is not a number".into());
        }
        let Some(&(x0, y0)) = points.first() else {
            return Ok(None);
        };
        // From the first point, because the differences are more exact than the coordinates.
        let doubled: f64 = points
            .windows(2)
            .map(|pair| {
                let ((ax, ay), (bx, by)) = (pair[0], pair[1]);
                (ax - x0) * (by - y0) - (bx - x0) * (ay - y0)
            })
            .sum();
        let line: LineString<f64> = points.into_iter().map(|(x, y)| Coord { x, y }).collect();
        let filled = Polygon::new(line, Vec::new());
        Ok(filled
            .bounding_rect()
            .filter(|_| doubled != 0.0)
            .map(|bounds| Ring {
                filled,
                bounds,
                area: doubled.abs(),
                // Clockwise.
                exterior: doubled < 0.0,
            }))
    }
}

/// Build polygons from the rings of one shapefile record, which come in any order. Clockwise
/// rings are exteriors; each of the others is a hole in the smallest exterior that covers all
/// of it. Rings without any area are left out.
pub fn assemble_rings(rings: Vec<Vec<(f64, f64)>>) -> Result<MultiPolygon<f64>, String> {
    let mut kept = Vec::with_capacity(rings.len());
    for ring in rings {
        kept.extend(Ring::new(ring)?);
    }
    let rings = kept;
    let owners = owners(&rings)?;
    // In the order of the file.
    let mut polygons: Vec<Option<Polygon<f64>>> = Vec::new();
    let mut holes = Vec::new();
    for (ring, owner) in rings.into_iter().zip(owners) {
        match owner {
            None => polygons.push(Some(ring.filled)),
            Some(owner) => {
                polygons.push(None);
                holes.push((owner, ring.filled.into_inner().0));
            }
        }
    }
    for (owner, hole) in holes {
        if let Some(polygon) = &mut polygons[owner] {
            polygon.interiors_push(hole);
        }
    }
    Ok(polygons.into_iter().flatten().collect())
}

/// For each ring that is a hole, the position of its exterior.
fn owners(rings: &[Ring]) -> Result<Vec<Option<usize>>, String> {
    let mut owners = vec![None; rings.len()];
    let mut by_area: Vec<usize> = (0..rings.len()).collect();
    by_area.sort_by(|a, b| rings[*b].area.total_cmp(&rings[*a].area));
    // From the largest, so that the last exterior found to cover a hole is the smallest.
    for (at, &outer) in by_area.iter().enumerate() {
        let mut prepared = None;
        for &inner in &by_area[at + 1..] {
            if !rings[outer].bounds.intersects(&rings[inner].bounds) {
                continue;
            }
            let relation = prepared
                .get_or_insert_with(|| PreparedGeometry::from(&rings[outer].filled))
                .relate(&rings[inner].filled);
            if relation.is_overlaps() {
                return Err("two of its rings cross each other".into());
            }
            if rings[outer].exterior && !rings[inner].exterior && relation.is_covers() {
                owners[inner] = Some(outer);
            }
        }
    }
    let lost = |(n, ring): (usize, &Ring)| !ring.exterior && owners[n].is_none();
    if rings.iter().enumerate().any(lost) {
        return Err(
            "it has a counter-clockwise ring, which is a hole, that no exterior covers".into(),
        );
    }
    Ok(owners)
}
