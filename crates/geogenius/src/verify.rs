//! Verification, inspection and the structural digest.

use crate::error::{Error, Result};
use crate::geom::envelope::{BBox, geographic_envelope};
use crate::geom::overlay::near_threshold;
use crate::geom::wkb::decode;
use crate::hex::hex;
use crate::store::conn::open_release_read;
use crate::writer::ReleaseMeta;
use diesel::connection::DefaultLoadingMode;
use diesel::prelude::*;
use diesel::sql_types::{BigInt, Binary, Double, Integer, Nullable, Text};
use geo::Validation;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::str::FromStr;
#[cfg(feature = "import")]
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::{AtomicI64, Ordering};

/// How many bytes of shapes may wait to be checked.
#[cfg(feature = "import")]
const WAITING_BYTES: usize = 64 << 20;

/// Result of checking one release file.
#[derive(Clone, Debug)]
pub struct VerificationReport {
    pub ok: bool,
    pub failures: Vec<String>,
    pub area_count: i64,
    pub boundary_count: i64,
}

/// Identity, report and digest of a closed release file.
#[derive(Clone, Debug)]
pub struct ReleaseSummary {
    pub meta: ReleaseMeta,
    pub report: VerificationReport,
    pub structural_digest: String,
    pub has_statistics: bool,
}

/// Check a release file. Failure strings follow spec 7.3.
pub fn verify_release(conn: &mut SqliteConnection) -> Result<VerificationReport> {
    let boundaries = check_boundaries(conn, None)?;
    report(conn, &boundaries)
}

fn report(conn: &mut SqliteConnection, boundaries: &BoundaryFaults) -> Result<VerificationReport> {
    let area_count = scalar(conn, "SELECT count(*) AS v FROM area")?;
    let boundary_count = scalar(conn, "SELECT count(*) AS v FROM boundary")?;
    let mut failures = Vec::new();
    if area_count == 0 {
        failures.push("release contains no areas".into());
    }
    let lacks = scalar(
        conn,
        "SELECT count(*) AS v FROM area
         JOIN area_type ON area_type.id = area.area_type_id
         JOIN policy ON policy.id = 1
         WHERE (policy.requires_geometry = 1 OR ifnull(area_type.requires_geometry, 0) = 1)
           AND NOT EXISTS (
             SELECT 1 FROM boundary WHERE boundary.area_id = area.id AND boundary.display_tier = 0
           )",
    )?;
    if lacks > 0 {
        failures.push(format!("{lacks} areas lack a boundary"));
    }
    let invalid = boundaries.invalid;
    if invalid > 0 {
        failures.push(format!("{invalid} boundaries have invalid geometry"));
    }
    let unread = boundary_count - boundaries.checked;
    if unread > 0 {
        failures.push(format!(
            "{unread} boundaries reference an area or source release outside the release"
        ));
    }
    let orphans = scalar(
        conn,
        "SELECT count(*) AS v FROM relation
         WHERE NOT EXISTS (SELECT 1 FROM area WHERE area.id = relation.parent_area_id)
            OR NOT EXISTS (SELECT 1 FROM area WHERE area.id = relation.child_area_id)",
    )?;
    if orphans > 0 {
        failures.push(format!(
            "{orphans} relations reference an area outside the release"
        ));
    }
    let sources = scalar(conn, "SELECT count(*) AS v FROM source_release")?;
    if sources == 0 {
        failures.push("release declares no source releases".into());
    }
    let boundary_index = boundaries.index;
    if boundary_index > 0 {
        failures.push(format!(
            "{boundary_index} boundary spatial index entries are missing, extraneous or too small"
        ));
    }
    let centroid_index = bad_centroid_index(conn)?;
    if centroid_index > 0 {
        failures.push(format!(
            "{centroid_index} centroid spatial index entries are missing, extraneous or too small"
        ));
    }
    Ok(VerificationReport {
        ok: failures.is_empty(),
        failures,
        area_count,
        boundary_count,
    })
}

/// Lowercase hex SHA-256 of the structural digest input.
pub fn structural_digest(conn: &mut SqliteConnection) -> Result<String> {
    digest(conn, |conn, hasher| {
        each_boundary(conn, |row| hash_boundary(hasher, &row))
    })
}

/// The digest, with the boundaries added by `boundaries`.
fn digest(
    conn: &mut SqliteConnection,
    boundaries: impl FnOnce(&mut SqliteConnection, &mut Sha256) -> Result<()>,
) -> Result<String> {
    let mut hasher = Sha256::new();
    hash_authorities(conn, &mut hasher)?;
    hash_area_types(conn, &mut hasher)?;
    hash_policy(conn, &mut hasher)?;
    hash_sources(conn, &mut hasher)?;
    hash_source_releases(conn, &mut hasher)?;
    hash_artifacts(conn, &mut hasher)?;
    hash_areas(conn, &mut hasher)?;
    hash_names(conn, &mut hasher)?;
    hash_codes(conn, &mut hasher)?;
    boundaries(conn, &mut hasher)?;
    hash_relations(conn, &mut hasher)?;
    Ok(hex(&hasher.finalize()))
}

/// Open a closed release file and read its identity, report and digest.
pub fn inspect_release(path: &Path) -> Result<ReleaseSummary> {
    let mut conn = open_release_read(path)?;
    let meta = read_meta(&mut conn)?;
    let mut faults = BoundaryFaults::default();
    let structural_digest = digest(&mut conn, |conn, hasher| {
        faults = check_boundaries(conn, Some(hasher))?;
        Ok(())
    })?;
    let report = report(&mut conn, &faults)?;
    let has_statistics = scalar(
        &mut conn,
        "SELECT count(*) AS v FROM sqlite_master WHERE name = 'sqlite_stat1'",
    )? > 0;
    Ok(ReleaseSummary {
        meta,
        report,
        structural_digest,
        has_statistics,
    })
}

/// What is wrong with the boundaries of a release, and with their spatial index.
#[derive(Default)]
struct BoundaryFaults {
    /// How many boundaries were checked. One that names a missing row is not among them.
    checked: i64,
    invalid: i64,
    index: i64,
}

#[derive(QueryableByName)]
struct BoundaryRow {
    #[diesel(sql_type = BigInt)]
    area_id: i64,
    #[diesel(sql_type = Text)]
    area_key: String,
    #[diesel(sql_type = Integer)]
    display_tier: i32,
    #[diesel(sql_type = Text)]
    source_key: String,
    #[diesel(sql_type = Text)]
    release_key: String,
    #[diesel(sql_type = Binary)]
    geom: Vec<u8>,
    #[diesel(sql_type = Binary)]
    display_geom: Vec<u8>,
    #[diesel(sql_type = Integer)]
    repaired: i32,
}

/// Hand every boundary to `each`, in the order of the digest. A national release has gigabytes
/// of them, so the join order is fixed: SQLite would otherwise sort the shapes themselves.
fn each_boundary(conn: &mut SqliteConnection, mut each: impl FnMut(BoundaryRow)) -> Result<()> {
    let rows = diesel::sql_query(
        "SELECT boundary.area_id, area.area_key, boundary.display_tier, source.source_key,
                source_release.release_key, boundary.geom, boundary.display_geom,
                boundary.repaired
         FROM area
         CROSS JOIN boundary ON boundary.area_id = area.id
         JOIN source_release ON source_release.id = boundary.source_release_id
         JOIN source ON source.id = source_release.source_id
         ORDER BY area.area_key, boundary.display_tier",
    )
    .load_iter::<BoundaryRow, DefaultLoadingMode>(conn)?;
    for row in rows {
        each(row?);
    }
    Ok(())
}

/// One boundary to check.
struct Shape {
    area_id: i64,
    display_tier: i32,
    geom: Vec<u8>,
}

/// Checks boundaries, on any number of threads at once.
struct BoundaryChecks {
    index: BTreeMap<i64, IndexBox>,
    invalid: AtomicI64,
    index_faults: AtomicI64,
}

impl BoundaryChecks {
    fn check(&self, shape: &Shape) {
        let geom = decode(&shape.geom).ok();
        if !geom.as_ref().is_some_and(|geom| geom.is_valid()) {
            self.invalid.fetch_add(1, Ordering::Relaxed);
        }
        if shape.display_tier != 0 {
            return;
        }
        let stored = self.index.get(&shape.area_id).zip(geom.as_ref());
        if !stored.is_some_and(|(stored, geom)| stored.holds(&geographic_envelope(geom))) {
            self.index_faults.fetch_add(1, Ordering::Relaxed);
        }
    }
}

/// Check every boundary, and add it to the digest when there is one. This thread reads the
/// shapes, once and in order.
fn check_boundaries(
    conn: &mut SqliteConnection,
    mut hasher: Option<&mut Sha256>,
) -> Result<BoundaryFaults> {
    let checks = BoundaryChecks {
        index: load_rtree(conn, "boundary_rtree")?,
        invalid: AtomicI64::new(0),
        index_faults: AtomicI64::new(0),
    };
    let mut seen = BTreeSet::new();
    let mut checked = 0;
    spread(&checks, |check| {
        each_boundary(conn, |row| {
            if let Some(hasher) = hasher.as_deref_mut() {
                hash_boundary(hasher, &row);
            }
            checked += 1;
            if row.display_tier == 0 {
                seen.insert(row.area_id);
            }
            check(Shape {
                area_id: row.area_id,
                display_tier: row.display_tier,
                geom: row.geom,
            });
        })
    })?;
    let extraneous = checks.index.keys().filter(|id| !seen.contains(id)).count();
    Ok(BoundaryFaults {
        checked,
        invalid: checks.invalid.into_inner(),
        index: checks.index_faults.into_inner() + extraneous as i64,
    })
}

/// Give `read` a function that has shapes checked on Rayon's threads: those of the pool that
/// this is called in, or else of the one that the process shares. All are checked on return.
///
/// When enough is waiting, the reading thread checks a shape itself. So it never blocks, which
/// could be for ever in a pool of one thread, and what is held in memory has a limit.
#[cfg(feature = "import")]
fn spread<T>(checks: &BoundaryChecks, read: impl FnOnce(&mut dyn FnMut(Shape)) -> T) -> T {
    let waiting = AtomicUsize::new(0);
    let waiting = &waiting;
    rayon::in_place_scope(|scope| {
        read(&mut |shape| {
            let bytes = shape.geom.len();
            if waiting.load(Ordering::Relaxed) + bytes > WAITING_BYTES {
                return checks.check(&shape);
            }
            waiting.fetch_add(bytes, Ordering::Relaxed);
            scope.spawn(move |_| {
                checks.check(&shape);
                drop(shape);
                waiting.fetch_sub(bytes, Ordering::Relaxed);
            });
        })
    })
}

/// A build that only reads has no thread pool.
#[cfg(not(feature = "import"))]
fn spread<T>(checks: &BoundaryChecks, read: impl FnOnce(&mut dyn FnMut(Shape)) -> T) -> T {
    read(&mut |shape| checks.check(&shape))
}

fn bad_centroid_index(conn: &mut SqliteConnection) -> Result<i64> {
    #[derive(QueryableByName)]
    struct Area {
        #[diesel(sql_type = BigInt)]
        id: i64,
        #[diesel(sql_type = Double)]
        lon: f64,
        #[diesel(sql_type = Double)]
        lat: f64,
    }
    let areas = diesel::sql_query(
        "SELECT id, centroid_lon AS lon, centroid_lat AS lat FROM area
         WHERE centroid_lon IS NOT NULL AND centroid_lat IS NOT NULL
           AND NOT EXISTS (
             SELECT 1 FROM boundary WHERE boundary.area_id = area.id AND boundary.display_tier = 0
           )",
    )
    .load::<Area>(conn)?;
    let stored = load_rtree(conn, "centroid_rtree")?;
    let mut bad = 0;
    let mut seen = BTreeSet::new();
    for area in &areas {
        seen.insert(area.id);
        let Some(stored_box) = stored.get(&area.id) else {
            bad += 1;
            continue;
        };
        if stored_box.min_x > area.lon
            || stored_box.max_x < area.lon
            || stored_box.min_y > area.lat
            || stored_box.max_y < area.lat
        {
            bad += 1;
        }
    }
    for id in stored.keys() {
        if !seen.contains(id) {
            bad += 1;
        }
    }
    Ok(bad)
}

struct IndexBox {
    min_x: f64,
    max_x: f64,
    min_y: f64,
    max_y: f64,
}

impl IndexBox {
    fn holds(&self, other: &BBox) -> bool {
        self.min_x <= other.min_x
            && self.max_x >= other.max_x
            && self.min_y <= other.min_y
            && self.max_y >= other.max_y
    }
}

fn load_rtree(conn: &mut SqliteConnection, table: &str) -> Result<BTreeMap<i64, IndexBox>> {
    #[derive(QueryableByName)]
    struct Row {
        #[diesel(sql_type = BigInt)]
        id: i64,
        #[diesel(sql_type = Double)]
        min_x: f64,
        #[diesel(sql_type = Double)]
        max_x: f64,
        #[diesel(sql_type = Double)]
        min_y: f64,
        #[diesel(sql_type = Double)]
        max_y: f64,
    }
    let sql = format!("SELECT id, min_x, max_x, min_y, max_y FROM {table}");
    let mut map = BTreeMap::new();
    for row in diesel::sql_query(sql).load::<Row>(conn)? {
        map.insert(
            row.id,
            IndexBox {
                min_x: row.min_x,
                max_x: row.max_x,
                min_y: row.min_y,
                max_y: row.max_y,
            },
        );
    }
    Ok(map)
}

pub(crate) fn read_meta(conn: &mut SqliteConnection) -> Result<ReleaseMeta> {
    Ok(ReleaseMeta {
        release_id: meta_id(conn, "release_id")?,
        run_id: meta_id(conn, "run_id")?,
        collection_key: meta_value(conn, "collection_key")?,
        release_key: meta_value(conn, "release_key")?,
        manifest_sha256: meta_value(conn, "manifest_sha256")?,
    })
}

fn meta_id<T: FromStr>(conn: &mut SqliteConnection, key: &str) -> Result<T> {
    let text = meta_value(conn, key)?;
    text.parse()
        .map_err(|_| Error::Constraint(format!("the release file's {key} {text:?} is not an id")))
}

fn meta_value(conn: &mut SqliteConnection, key: &str) -> Result<String> {
    #[derive(QueryableByName)]
    struct Row {
        #[diesel(sql_type = Text)]
        v: String,
    }
    diesel::sql_query("SELECT value AS v FROM meta WHERE key = ?")
        .bind::<Text, _>(key)
        .load::<Row>(conn)?
        .into_iter()
        .next()
        .map(|row| row.v)
        .ok_or_else(|| Error::NotFound(format!("meta key {key}")))
}

fn scalar(conn: &mut SqliteConnection, sql: &str) -> Result<i64> {
    #[derive(QueryableByName)]
    struct Row {
        #[diesel(sql_type = BigInt)]
        v: i64,
    }
    Ok(diesel::sql_query(sql)
        .load::<Row>(conn)?
        .into_iter()
        .next()
        .map(|row| row.v)
        .unwrap_or(0))
}

/// Feed one row: its table, then each field as a presence byte, a length and the bytes.
/// No value can pass for another value, for a missing one, or for a second row.
fn feed(hasher: &mut Sha256, table: &str, fields: &[Option<&[u8]>]) {
    for field in std::iter::once(&Some(table.as_bytes())).chain(fields) {
        match field {
            Some(bytes) => {
                hasher.update([1]);
                hasher.update((bytes.len() as u64).to_le_bytes());
                hasher.update(bytes);
            }
            None => hasher.update([0]),
        }
    }
}

fn text(value: &str) -> Option<&[u8]> {
    Some(value.as_bytes())
}

fn opt(value: &Option<String>) -> Option<&[u8]> {
    value.as_deref().map(str::as_bytes)
}

fn hash_authorities(conn: &mut SqliteConnection, hasher: &mut Sha256) -> Result<()> {
    #[derive(QueryableByName)]
    struct Row {
        #[diesel(sql_type = Text)]
        key: String,
        #[diesel(sql_type = Text)]
        name: String,
    }
    for row in
        diesel::sql_query("SELECT key, name FROM authority ORDER BY key").load::<Row>(conn)?
    {
        feed(hasher, "authority", &[text(&row.key), text(&row.name)]);
    }
    Ok(())
}

fn hash_area_types(conn: &mut SqliteConnection, hasher: &mut Sha256) -> Result<()> {
    #[derive(QueryableByName)]
    struct Row {
        #[diesel(sql_type = Text)]
        key: String,
        #[diesel(sql_type = Integer)]
        rank: i32,
        #[diesel(sql_type = Nullable<Integer>)]
        requires_geometry: Option<i32>,
    }
    for row in diesel::sql_query("SELECT key, rank, requires_geometry FROM area_type ORDER BY key")
        .load::<Row>(conn)?
    {
        feed(
            hasher,
            "area_type",
            &[
                text(&row.key),
                text(&row.rank.to_string()),
                opt(&row.requires_geometry.map(|v| v.to_string())),
            ],
        );
    }
    Ok(())
}

fn hash_policy(conn: &mut SqliteConnection, hasher: &mut Sha256) -> Result<()> {
    feed(
        hasher,
        "policy",
        &[text(
            &scalar(
                conn,
                "SELECT requires_geometry AS v FROM policy WHERE id = 1",
            )?
            .to_string(),
        )],
    );
    Ok(())
}

fn hash_sources(conn: &mut SqliteConnection, hasher: &mut Sha256) -> Result<()> {
    #[derive(QueryableByName)]
    struct Row {
        #[diesel(sql_type = Text)]
        source_key: String,
        #[diesel(sql_type = Text)]
        provider: String,
        #[diesel(sql_type = Text)]
        license: String,
        #[diesel(sql_type = Nullable<Text>)]
        attribution: Option<String>,
    }
    for row in diesel::sql_query(
        "SELECT source_key, provider, license, attribution FROM source ORDER BY source_key",
    )
    .load::<Row>(conn)?
    {
        feed(
            hasher,
            "source",
            &[
                text(&row.source_key),
                text(&row.provider),
                text(&row.license),
                opt(&row.attribution),
            ],
        );
    }
    Ok(())
}

fn hash_source_releases(conn: &mut SqliteConnection, hasher: &mut Sha256) -> Result<()> {
    #[derive(QueryableByName)]
    struct Row {
        #[diesel(sql_type = Text)]
        source_key: String,
        #[diesel(sql_type = Text)]
        release_key: String,
        #[diesel(sql_type = Nullable<Text>)]
        source_date: Option<String>,
    }
    for row in diesel::sql_query(
        "SELECT source.source_key, source_release.release_key, source_release.source_date
         FROM source_release JOIN source ON source.id = source_release.source_id
         ORDER BY source.source_key, source_release.release_key",
    )
    .load::<Row>(conn)?
    {
        feed(
            hasher,
            "source_release",
            &[
                text(&row.source_key),
                text(&row.release_key),
                opt(&row.source_date),
            ],
        );
    }
    Ok(())
}

fn hash_artifacts(conn: &mut SqliteConnection, hasher: &mut Sha256) -> Result<()> {
    #[derive(QueryableByName)]
    struct Row {
        #[diesel(sql_type = Text)]
        logical_name: String,
        #[diesel(sql_type = Text)]
        format: String,
        #[diesel(sql_type = Nullable<Text>)]
        url: Option<String>,
        #[diesel(sql_type = Integer)]
        operator_supplied: i32,
        #[diesel(sql_type = Text)]
        expected_sha256: String,
        #[diesel(sql_type = BigInt)]
        expected_bytes: i64,
        #[diesel(sql_type = Integer)]
        required: i32,
        #[diesel(sql_type = Text)]
        members: String,
        #[diesel(sql_type = Nullable<Text>)]
        cache_key: Option<String>,
        #[diesel(sql_type = Nullable<Text>)]
        observed_sha256: Option<String>,
        #[diesel(sql_type = Nullable<BigInt>)]
        observed_bytes: Option<i64>,
    }
    for row in diesel::sql_query(
        "SELECT logical_name, format, url, operator_supplied, expected_sha256, expected_bytes,
                required, members, cache_key, observed_sha256, observed_bytes
         FROM artifact ORDER BY logical_name",
    )
    .load::<Row>(conn)?
    {
        feed(
            hasher,
            "artifact",
            &[
                text(&row.logical_name),
                text(&row.format),
                opt(&row.url),
                text(&row.operator_supplied.to_string()),
                text(&row.expected_sha256),
                text(&row.expected_bytes.to_string()),
                text(&row.required.to_string()),
                text(&row.members),
                opt(&row.cache_key),
                opt(&row.observed_sha256),
                opt(&row.observed_bytes.map(|v| v.to_string())),
            ],
        );
    }
    Ok(())
}

fn hash_areas(conn: &mut SqliteConnection, hasher: &mut Sha256) -> Result<()> {
    #[derive(QueryableByName)]
    struct Row {
        #[diesel(sql_type = Text)]
        area_key: String,
        #[diesel(sql_type = Text)]
        authority: String,
        #[diesel(sql_type = Text)]
        area_type: String,
        #[diesel(sql_type = Text)]
        code: String,
        #[diesel(sql_type = Nullable<Text>)]
        official_name: Option<String>,
        #[diesel(sql_type = Nullable<Double>)]
        centroid_lon: Option<f64>,
        #[diesel(sql_type = Nullable<Double>)]
        centroid_lat: Option<f64>,
        #[diesel(sql_type = Integer)]
        centroid_given: i32,
        #[diesel(sql_type = Text)]
        attributes: String,
        #[diesel(sql_type = Nullable<Text>)]
        retired_at: Option<String>,
        #[diesel(sql_type = Nullable<Text>)]
        successor_area_key: Option<String>,
    }
    for row in diesel::sql_query(
        "SELECT area.area_key, authority.key AS authority, area_type.key AS area_type, area.code,
                area.official_name, area.centroid_lon, area.centroid_lat, area.centroid_given,
                area.attributes, area.retired_at, area.successor_area_key
         FROM area
         JOIN authority ON authority.id = area.authority_id
         JOIN area_type ON area_type.id = area.area_type_id
         ORDER BY area.area_key",
    )
    .load::<Row>(conn)?
    {
        let given = |value: Option<f64>| {
            value
                .filter(|_| row.centroid_given == 1)
                .map(|value| format!("{:016x}", value.to_bits()))
        };
        let (lon, lat) = (given(row.centroid_lon), given(row.centroid_lat));
        feed(
            hasher,
            "area",
            &[
                text(&row.area_key),
                text(&row.authority),
                text(&row.area_type),
                text(&row.code),
                opt(&row.official_name),
                opt(&lon),
                opt(&lat),
                text(&row.centroid_given.to_string()),
                text(&row.attributes),
                opt(&row.retired_at),
                opt(&row.successor_area_key),
            ],
        );
    }
    Ok(())
}

fn hash_names(conn: &mut SqliteConnection, hasher: &mut Sha256) -> Result<()> {
    #[derive(QueryableByName)]
    struct Row {
        #[diesel(sql_type = Text)]
        area_key: String,
        #[diesel(sql_type = Text)]
        name: String,
        #[diesel(sql_type = Text)]
        kind: String,
        #[diesel(sql_type = Nullable<Text>)]
        locale: Option<String>,
    }
    for row in diesel::sql_query(
        "SELECT area.area_key, area_name.name, area_name.kind, area_name.locale
         FROM area_name JOIN area ON area.id = area_name.area_id
         ORDER BY area.area_key, area_name.kind, area_name.name, area_name.locale",
    )
    .load::<Row>(conn)?
    {
        feed(
            hasher,
            "name",
            &[
                text(&row.area_key),
                text(&row.kind),
                text(&row.name),
                opt(&row.locale),
            ],
        );
    }
    Ok(())
}

fn hash_codes(conn: &mut SqliteConnection, hasher: &mut Sha256) -> Result<()> {
    #[derive(QueryableByName)]
    struct Row {
        #[diesel(sql_type = Text)]
        area_key: String,
        #[diesel(sql_type = Text)]
        code_type: String,
        #[diesel(sql_type = Text)]
        code_value: String,
    }
    for row in diesel::sql_query(
        "SELECT area.area_key, area_code.code_type, area_code.code_value
         FROM area_code JOIN area ON area.id = area_code.area_id
         ORDER BY area.area_key, area_code.code_type, area_code.code_value",
    )
    .load::<Row>(conn)?
    {
        feed(
            hasher,
            "code",
            &[
                text(&row.area_key),
                text(&row.code_type),
                text(&row.code_value),
            ],
        );
    }
    Ok(())
}

fn hash_boundary(hasher: &mut Sha256, row: &BoundaryRow) {
    feed(
        hasher,
        "boundary",
        &[
            text(&row.area_key),
            text(&row.display_tier.to_string()),
            text(&row.source_key),
            text(&row.release_key),
            Some(&row.geom),
            Some(&row.display_geom),
            text(&row.repaired.to_string()),
        ],
    );
}

fn hash_relations(conn: &mut SqliteConnection, hasher: &mut Sha256) -> Result<()> {
    #[derive(QueryableByName)]
    struct Row {
        #[diesel(sql_type = Text)]
        parent_key: String,
        #[diesel(sql_type = Text)]
        child_key: String,
        #[diesel(sql_type = Text)]
        relation_type: String,
        #[diesel(sql_type = Nullable<Double>)]
        child_coverage: Option<f64>,
        #[diesel(sql_type = Nullable<Double>)]
        intersection_area_m2: Option<f64>,
    }
    for row in diesel::sql_query(
        "SELECT parent.area_key AS parent_key, child.area_key AS child_key, relation.relation_type,
                relation.child_coverage, relation.intersection_area_m2
         FROM relation
         JOIN area AS parent ON parent.id = relation.parent_area_id
         JOIN area AS child ON child.id = relation.child_area_id
         ORDER BY parent.area_key, child.area_key",
    )
    .load::<Row>(conn)?
    {
        let measured = row.intersection_area_m2.is_some();
        let class = if measured && row.child_coverage.is_some_and(near_threshold) {
            None
        } else {
            Some(row.relation_type)
        };
        feed(
            hasher,
            "relation",
            &[
                text(&row.parent_key),
                text(&row.child_key),
                text(if measured { "measured" } else { "asserted" }),
                opt(&class),
            ],
        );
    }
    Ok(())
}
