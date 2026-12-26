//! The members of a zip archive that make up its shapefile.

use std::fs::File;
use std::io::{BufReader, Read, Seek, Write};
use std::path::Path;
use zip::ZipArchive;

const MAX_MEMBERS: usize = 10_000;

/// Which sidecars there are. The `.shp` always is.
#[derive(Default)]
pub(super) struct Extracted {
    pub shx: bool,
    pub dbf: bool,
    pub prj: bool,
    pub cpg: bool,
}

/// Write the archive's shapefile to `dir` as `layer.shp` and so on. No name from the archive is
/// ever used for a file.
pub(super) fn extract(
    source: impl Read + Seek,
    dir: &Path,
    max_bytes: u64,
    cancelled: &(dyn Fn() -> bool + Sync),
) -> Result<Extracted, String> {
    let cannot = |error: zip::result::ZipError| format!("cannot be read as a zip archive: {error}");
    let mut archive = ZipArchive::new(BufReader::new(source)).map_err(cannot)?;
    if archive.len() > MAX_MEMBERS {
        return Err("contains more than 10_000 members".into());
    }
    if archive.has_duplicate_names() {
        return Err("contains two members with the same name".into());
    }
    let names = (0..archive.len())
        .map(|n| match archive.name_for_index(n) {
            Some(Ok(name)) => Ok(name.into_owned()),
            Some(Err(error)) => Err(cannot(error)),
            None => Err(format!("has no member {n}")),
        })
        .collect::<Result<Vec<_>, _>>()?;
    if let Some(name) = names.iter().find(|name| escapes(name)) {
        return Err(format!("contains the member {name:?}, which leaves it"));
    }
    let stem = layer(&names)?;
    let mut left = max_bytes;
    let mut take = |extension: &str| -> Result<bool, String> {
        let Some(index) = member(&names, stem, extension)? else {
            return Ok(false);
        };
        let failed = |error: String| format!("member {:?}: {error}", names[index]);
        let mut member = archive
            .by_index(index)
            .map_err(|error| failed(error.to_string()))?;
        let mut file = File::create(dir.join(format!("layer{extension}")))
            .map_err(|error| failed(error.to_string()))?;
        let mut buffer = vec![0; 256 * 1024];
        loop {
            if cancelled() {
                return Err("the import was cancelled".into());
            }
            let read = member
                .read(&mut buffer)
                .map_err(|error| failed(error.to_string()))?;
            if read == 0 {
                return Ok(true);
            }
            // What it says of its own size is not to be relied on.
            left = left
                .checked_sub(read as u64)
                .ok_or_else(|| format!("extracts to more than the {max_bytes} bytes allowed"))?;
            file.write_all(&buffer[..read])
                .map_err(|error| failed(error.to_string()))?;
        }
    };
    take(".shp")?;
    Ok(Extracted {
        shx: take(".shx")?,
        dbf: take(".dbf")?,
        prj: take(".prj")?,
        cpg: take(".cpg")?,
    })
}

fn escapes(name: &str) -> bool {
    name.starts_with(['/', '\\']) || name.split(['/', '\\']).any(|part| part == "..")
}

/// The path of the only `.shp`, without the extension.
fn layer(names: &[String]) -> Result<&str, String> {
    let layers: Vec<&str> = names
        .iter()
        .filter_map(|name| name.strip_suffix(".shp"))
        .collect();
    match layers[..] {
        [only] => Ok(only),
        [] => {
            let similar: Vec<&str> = names
                .iter()
                .filter(|name| name.to_lowercase().ends_with(".shp"))
                .map(String::as_str)
                .collect();
            let found = if similar.is_empty() {
                String::new()
            } else {
                format!(
                    "; found {}, but the extension must be in lower case",
                    similar.join(", ")
                )
            };
            Err(format!("contains no .shp member{found}"))
        }
        _ => {
            let layers: Vec<String> = layers.iter().map(|stem| format!("{stem}.shp")).collect();
            Err(format!(
                "contains more than one .shp member ({}); picking one would publish half a dataset",
                layers.join(", ")
            ))
        }
    }
}

/// The member that belongs to the layer. One that differs only in case could be meant as well.
fn member(names: &[String], stem: &str, extension: &str) -> Result<Option<usize>, String> {
    let wanted = format!("{stem}{extension}");
    let folded = wanted.to_lowercase();
    let similar: Vec<&str> = names
        .iter()
        .filter(|name| name.to_lowercase() == folded)
        .map(String::as_str)
        .collect();
    if similar.len() > 1 {
        return Err(format!(
            "contains members that differ only in case: {}",
            similar.join(", ")
        ));
    }
    Ok(names.iter().position(|name| *name == wanted))
}
