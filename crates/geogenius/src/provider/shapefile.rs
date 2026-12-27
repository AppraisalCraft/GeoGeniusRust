//! Shapefiles in zip archives.

mod archive;
mod ogr2ogr;
mod rings;
mod table;

use super::geojson::{GeoJsonProvider, stage_geojson_seq};
use super::prj::{self, Crs};
use super::{
    ArtifactRead, Emit, Normalized, Provider, ProviderError, Relations, ShapefileMode,
    StageContext, StagedRow,
};
use crate::manifest::{Artifact, Manifest};
use crate::writer::AssertedRelation;
use geo_types::Geometry;
pub use rings::assemble_rings;
use serde_json::{Map, Value};
use shapefile::header::Header;
use shapefile::record::traits::HasXY;
use shapefile::{PolygonRing, ReadableShape, Shape};
use std::fs::File;
use std::io::{BufReader, Cursor, Read, Seek, SeekFrom};
use std::path::Path;
use table::Table;

/// The file header, and that of each entry of a `.shx`.
const HEADER: u64 = 100;
const INDEX_ENTRY: u64 = 8;
const FALLBACK: &str = "`ShapefileMode::Ogr2ogr` can read it if GDAL is installed";

/// The provider `shapefile`: like `geojson`, for zip archives. It reads one shapefile of each,
/// and has the same options.
pub struct ShapefileProvider;

impl Provider for ShapefileProvider {
    fn required_options(&self) -> &'static [&'static str] {
        GeoJsonProvider.required_options()
    }

    fn validate_options(&self, options: &Map<String, Value>) -> Result<(), String> {
        GeoJsonProvider.validate_options(options)
    }

    fn stage(
        &self,
        _: &Manifest,
        artifact: &Artifact,
        source: &mut dyn ArtifactRead,
        emit: &mut dyn Emit,
        ctx: &StageContext<'_>,
    ) -> Result<(), ProviderError> {
        stage_shapefile(artifact, source, emit, ctx)
    }

    fn normalize(&self, manifest: &Manifest, row: &StagedRow) -> Result<Normalized, ProviderError> {
        GeoJsonProvider.normalize(manifest, row)
    }

    fn relations(&self, manifest: &Manifest) -> Relations {
        GeoJsonProvider.relations(manifest)
    }

    fn asserted_relations(&self, manifest: &Manifest, row: &StagedRow) -> Vec<AssertedRelation> {
        GeoJsonProvider.asserted_relations(manifest, row)
    }
}

/// Emit the records of the only shapefile in an archive, or of the one that the artifact's
/// `members` name, each with its row of the attribute table.
///
/// It is extracted to a directory of its own in `ctx.work_dir`, which is removed again.
pub fn stage_shapefile(
    artifact: &Artifact,
    source: &mut dyn ArtifactRead,
    emit: &mut dyn Emit,
    ctx: &StageContext<'_>,
) -> Result<(), ProviderError> {
    let name = &artifact.logical_name;
    let failed = |reason: String| ProviderError(format!("artifact {name} {reason}"));
    let dir = tempfile::Builder::new()
        .prefix("shapefile-")
        .tempdir_in(ctx.work_dir)
        .map_err(|error| failed(format!("cannot be extracted: {error}")))?;
    let found = archive::extract(
        source,
        &artifact.members,
        dir.path(),
        ctx.max_extract_bytes,
        ctx.cancelled,
    )
    .map_err(failed)?;
    let member = |extension: &str| dir.path().join(format!("layer.{extension}"));
    match ctx.shapefile_mode {
        ShapefileMode::Ogr2ogr => {
            let output = member("geojsonseq");
            ogr2ogr::convert("ogr2ogr", &member("shp"), &output, ctx.cancelled)
                .map_err(|reason| failed(format!("cannot be converted: {reason}")))?;
            let mut converted = File::open(&output)
                .map_err(|error| failed(format!("was converted, but not to a file: {error}")))?;
            stage_geojson_seq(artifact, &mut converted, emit, ctx)
        }
        ShapefileMode::Native => {
            for (there, extension) in [
                (found.shx, ".shx"),
                (found.dbf, ".dbf"),
                (found.prj, ".prj"),
            ] {
                if !there {
                    return Err(failed(format!(
                        "is missing the {extension} member that belongs to its .shp"
                    )));
                }
            }
            let system =
                start_of(&member("prj")).map_err(|reason| failed(format!(".prj: {reason}")))?;
            if let Crs::Other(system) = prj::classify(&system) {
                return Err(failed(format!(
                    "is in the coordinate system {system}, but only longitude and latitude in \
                     WGS 84 or NAD83 are read; {FALLBACK}"
                )));
            }
            let cpg = if found.cpg {
                Some(start_of(&member("cpg")).map_err(|reason| failed(format!(".cpg: {reason}")))?)
            } else {
                None
            };
            let mut table = Table::open(&member("dbf"), cpg.as_deref())
                .map_err(|reason| failed(format!(".dbf: {reason}")))?;
            let indexed = count_indexed(&member("shx"))
                .map_err(|reason| failed(format!(".shx: {reason}")))?;
            let mut shapes = Shapes::open(&member("shp"), ctx.max_feature_bytes)
                .map_err(|reason| failed(format!(".shp: {reason}")))?;
            let count = shapes
                .count()
                .map_err(|reason| failed(format!(".shp: {reason}")))?;
            let (records, deleted) = (u64::from(table.records), u64::from(table.deleted));
            if [indexed, records, records - deleted] != [count; 3] {
                let deletions = if deleted > 0 {
                    format!(
                        ". The attribute table has deleted records, so its rows cannot be matched \
                         to the shapes; {FALLBACK}"
                    )
                } else {
                    String::new()
                };
                return Err(failed(format!(
                    "has files that disagree: the .shp has {count} shapes, the .shx lists \
                     {indexed}, and the .dbf has {records} records, {} of them not deleted\
                     {deletions}",
                    records - deleted
                )));
            }
            let mut rows = table.rows();
            for n in 1..=count {
                let at = |reason: String| failed(format!("record {n}: {reason}"));
                let geometry = shapes.next().map_err(at)?;
                let payload = rows
                    .next()
                    .unwrap_or_else(|| Err("the attribute table ends before it".into()))
                    .map_err(at)?;
                emit.emit(vec![StagedRow {
                    artifact: name.clone(),
                    payload,
                    geometry,
                }])?;
            }
            Ok(())
        }
    }
}

/// The text of a small file.
fn start_of(path: &Path) -> Result<String, String> {
    let mut bytes = Vec::new();
    File::open(path)
        .and_then(|file| file.take(64 * 1024).read_to_end(&mut bytes))
        .map_err(|error| error.to_string())?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// Open a `.shp` or `.shx`, and give the length that its header states.
fn open(path: &Path) -> Result<(BufReader<File>, u64), String> {
    let file = File::open(path).map_err(|error| error.to_string())?;
    let size = file.metadata().map_err(|error| error.to_string())?.len();
    let mut source = BufReader::new(file);
    let header = Header::read_from(&mut source).map_err(|error| error.to_string())?;
    // In words of two bytes.
    let stated = u64::try_from(header.file_length).unwrap_or(0) * 2;
    if stated < HEADER || stated > size {
        return Err(format!(
            "its header says that it has {stated} bytes, but it has {size}"
        ));
    }
    Ok((source, stated))
}

fn count_indexed(path: &Path) -> Result<u64, String> {
    let (_, size) = open(path)?;
    if !(size - HEADER).is_multiple_of(INDEX_ENTRY) {
        return Err("it ends within an entry".into());
    }
    Ok((size - HEADER) / INDEX_ENTRY)
}

/// The shapes of a `.shp`, in order. The crate's own reader would trust the size that a record
/// states, so each record is read here and only its content is left to the crate.
struct Shapes {
    source: BufReader<File>,
    at: u64,
    end: u64,
    /// The most bytes a record may have.
    limit: usize,
    record: Vec<u8>,
}

impl Shapes {
    fn open(path: &Path, limit: usize) -> Result<Shapes, String> {
        let (source, end) = open(path)?;
        Ok(Shapes {
            source,
            at: HEADER,
            end,
            limit,
            record: Vec::new(),
        })
    }

    /// How many there are. Reads only their headers, and checks each.
    fn count(&mut self) -> Result<u64, String> {
        let mut count = 0;
        while self.at < self.end {
            count += 1;
            let size = self
                .header()
                .map_err(|reason| format!("record {count}: {reason}"))?;
            self.source
                .seek_relative(size as i64)
                .map_err(|error| error.to_string())?;
        }
        self.at = HEADER;
        self.source
            .seek(SeekFrom::Start(HEADER))
            .map_err(|error| error.to_string())?;
        Ok(count)
    }

    /// Read the header of the next record, and give the size of its content.
    fn header(&mut self) -> Result<usize, String> {
        let mut header = [0; 8];
        self.source
            .read_exact(&mut header)
            .map_err(|error| error.to_string())?;
        let words = i32::from_be_bytes([header[4], header[5], header[6], header[7]]);
        let size = u64::try_from(words).map_err(|_| "it states a negative size")? * 2;
        if size > self.limit as u64 {
            return Err(format!(
                "it states {size} bytes, over the {} byte limit",
                self.limit
            ));
        }
        self.at += 8 + size;
        if self.at > self.end {
            return Err("the file ends within it".into());
        }
        Ok(size as usize)
    }

    fn next(&mut self) -> Result<Option<Geometry<f64>>, String> {
        let size = self.header()?;
        self.record.resize(size, 0);
        self.source
            .read_exact(&mut self.record)
            .map_err(|error| error.to_string())?;
        check_counts(&self.record)?;
        let size = i32::try_from(size).map_err(|_| "it is too large")?;
        let shape = Shape::read_from(&mut Cursor::new(&self.record[..]), size)
            .map_err(|error| error.to_string())?;
        let rings = match shape {
            Shape::NullShape => return Ok(None),
            Shape::Polygon(polygon) => points(polygon.into_inner()),
            Shape::PolygonM(polygon) => points(polygon.into_inner()),
            Shape::PolygonZ(polygon) => points(polygon.into_inner()),
            other => return Err(format!("it is a {}, not a polygon", other.shapetype())),
        };
        assemble_rings(rings).map(|shape| Some(shape.into()))
    }
}

fn points<P: HasXY>(rings: Vec<PolygonRing<P>>) -> Vec<Vec<(f64, f64)>> {
    rings
        .into_iter()
        .map(|ring| {
            let points = ring.into_inner();
            points.iter().map(|point| (point.x(), point.y())).collect()
        })
        .collect()
}

/// The crate makes room for as many rings and points as a polygon states before it finds that
/// they are not there. It also takes for granted that the first ring starts at the first point.
fn check_counts(record: &[u8]) -> Result<(), String> {
    let number = |at: usize| {
        let bytes = record.get(at..at + 4)?.try_into().ok()?;
        Some(i32::from_le_bytes(bytes))
    };
    if !matches!(number(0), Some(5 | 15 | 25)) {
        return Ok(());
    }
    let count = |at| number(at).and_then(|count| u64::try_from(count).ok());
    let (Some(rings), Some(points)) = (count(36), count(40)) else {
        return Err("it does not state its rings and points".into());
    };
    if 44 + 4 * rings + 16 * points > record.len() as u64 {
        return Err(format!(
            "it states {rings} rings with {points} points, more than it has"
        ));
    }
    if rings > 0 && number(44) != Some(0) {
        return Err("its first ring does not start at its first point".into());
    }
    Ok(())
}
