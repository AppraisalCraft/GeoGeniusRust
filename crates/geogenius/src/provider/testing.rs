//! Writes shapefiles exactly as told, mistakes included.

use std::fs::File;
use std::io::{Seek, Write};
use std::path::Path;
use zip::write::SimpleFileOptions;

/// A layer of polygons and the files that go with it.
#[derive(Clone, Debug, Default)]
pub struct TestLayer {
    /// Within the archive. Empty for its top.
    pub dir: String,
    pub stem: String,
    /// `NAME`, or `NAME:TYPE:WIDTH` with a type of a DBF file, or `NAME:TYPE:WIDTH:DECIMALS`.
    pub fields: Vec<String>,
    pub records: Vec<TestRecord>,
    pub prj: Option<String>,
    pub cpg: Option<String>,
    pub extra_members: Vec<(String, Vec<u8>)>,
    /// How many entries the index has, if not one for each record.
    pub shx_entries: Option<u32>,
    /// The byte in the DBF header that says what its text is encoded in.
    pub language: u8,
}

/// A shape and its row.
#[derive(Clone, Debug, Default)]
pub struct TestRecord {
    /// Written in this order and direction. Without any, the shape is null.
    pub rings: Vec<Vec<(f64, f64)>>,
    /// UTF-8 when the layer's `cpg` is "UTF-8", and ISO-8859-1 otherwise.
    pub values: Vec<String>,
    pub deleted: bool,
}

/// Write a zip archive of `members`.
pub fn write_shapefile_zip(path: &Path, layer: &TestLayer) {
    write_zip(File::create(path).unwrap(), &members(layer));
}

/// Write files into an archive under exactly these names.
pub fn write_zip(to: impl Write + Seek, members: &[(String, Vec<u8>)]) {
    let mut zip = zip::ZipWriter::new(to);
    for (name, bytes) in members {
        zip.start_file(name.as_str(), SimpleFileOptions::default())
            .unwrap();
        zip.write_all(bytes).unwrap();
    }
    zip.finish().unwrap();
}

/// The files of a layer: `.shp`, `.shx` and `.dbf`, then those that are there, then the extra ones.
pub fn members(layer: &TestLayer) -> Vec<(String, Vec<u8>)> {
    let name = |extension: &str| match layer.dir.as_str() {
        "" => format!("{}{extension}", layer.stem),
        dir => format!("{dir}/{}{extension}", layer.stem),
    };
    let (shp, shx) = shapes(layer);
    let mut members = vec![
        (name(".shp"), shp),
        (name(".shx"), shx),
        (name(".dbf"), table(layer)),
    ];
    let text = |text: &Option<String>| text.as_ref().map(|text| text.clone().into_bytes());
    members.extend(text(&layer.prj).map(|bytes| (name(".prj"), bytes)));
    members.extend(text(&layer.cpg).map(|bytes| (name(".cpg"), bytes)));
    members.extend(layer.extra_members.iter().cloned());
    members
}

fn shapes(layer: &TestLayer) -> (Vec<u8>, Vec<u8>) {
    let (mut shp, mut shx) = (vec![0; 100], vec![0; 100]);
    for (n, record) in layer.records.iter().enumerate() {
        let content = polygon(&record.rings);
        let words = ((content.len() / 2) as i32).to_be_bytes();
        shx.extend(((shp.len() / 2) as i32).to_be_bytes());
        shx.extend(words);
        shp.extend((n as i32 + 1).to_be_bytes());
        shp.extend(words);
        shp.extend(content);
    }
    if let Some(entries) = layer.shx_entries {
        shx.resize(100 + 8 * entries as usize, 0);
    }
    for file in [&mut shp, &mut shx] {
        let words = (file.len() / 2) as i32;
        file[..4].copy_from_slice(&9994i32.to_be_bytes());
        file[24..28].copy_from_slice(&words.to_be_bytes());
        file[28..32].copy_from_slice(&1000i32.to_le_bytes());
        file[32..36].copy_from_slice(&5i32.to_le_bytes());
    }
    (shp, shx)
}

fn polygon(rings: &[Vec<(f64, f64)>]) -> Vec<u8> {
    if rings.is_empty() {
        return 0i32.to_le_bytes().to_vec();
    }
    let points = || rings.iter().flatten();
    let least = |of: fn(&(f64, f64)) -> f64| points().map(of).fold(f64::INFINITY, f64::min);
    let most = |of: fn(&(f64, f64)) -> f64| points().map(of).fold(f64::NEG_INFINITY, f64::max);
    let mut bytes = 5i32.to_le_bytes().to_vec();
    for bound in [least(|p| p.0), least(|p| p.1), most(|p| p.0), most(|p| p.1)] {
        bytes.extend(bound.to_le_bytes());
    }
    bytes.extend((rings.len() as i32).to_le_bytes());
    bytes.extend((points().count() as i32).to_le_bytes());
    let mut start = 0;
    for ring in rings {
        bytes.extend((start as i32).to_le_bytes());
        start += ring.len();
    }
    for (x, y) in points() {
        bytes.extend(x.to_le_bytes());
        bytes.extend(y.to_le_bytes());
    }
    bytes
}

fn table(layer: &TestLayer) -> Vec<u8> {
    let encode = |text: &str| -> Vec<u8> {
        if layer.cpg.as_deref() == Some("UTF-8") {
            text.into()
        } else {
            text.chars().map(|char| char as u8).collect()
        }
    };
    let mut descriptors = Vec::new();
    let mut widths = Vec::new();
    for field in &layer.fields {
        let parts: Vec<&str> = field.split(':').collect();
        let number = |n: usize, default: u8| parts.get(n).map_or(default, |p| p.parse().unwrap());
        let (kind, width) = (
            parts.get(1).map_or(b'C', |kind| kind.as_bytes()[0]),
            number(2, 40),
        );
        let mut descriptor = [0; 32];
        let name = encode(parts[0]);
        descriptor[..name.len()].copy_from_slice(&name);
        descriptor[11] = kind;
        descriptor[16] = width;
        descriptor[17] = number(3, 0);
        descriptors.extend(descriptor);
        widths.push((kind, usize::from(width)));
    }
    descriptors.push(b'\r');
    let mut bytes = vec![3, 126, 1, 1];
    bytes.extend((layer.records.len() as u32).to_le_bytes());
    bytes.extend((32 + descriptors.len() as u16).to_le_bytes());
    let width: usize = widths.iter().map(|(_, width)| width).sum();
    bytes.extend((1 + width as u16).to_le_bytes());
    bytes.resize(32, 0);
    bytes[29] = layer.language;
    bytes.extend(descriptors);
    for record in &layer.records {
        bytes.push(if record.deleted { b'*' } else { b' ' });
        for (value, (kind, width)) in record.values.iter().zip(&widths) {
            let mut value = encode(value);
            assert!(value.len() <= *width, "{value:?} is too long");
            let blank = vec![b' '; width - value.len()];
            // Numbers stand to the right.
            if matches!(kind, b'N' | b'F') {
                value.splice(..0, blank);
            } else {
                value.extend(blank);
            }
            bytes.extend(value);
        }
    }
    bytes.push(0x1a);
    bytes
}
