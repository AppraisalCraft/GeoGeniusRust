//! The coordinate system that a `.prj` file names.

/// What a boundary's coordinates are measured in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Crs {
    /// Longitude and latitude in WGS 84.
    Wgs84,
    /// Longitude and latitude in NAD83, which are used as if they were WGS 84.
    Nad83,
    /// Anything else, with the start of its description.
    Other(String),
}

/// Read well-known text, in the spelling of ESRI, of GDAL or of WKT 2.
pub fn classify(wkt: &str) -> Crs {
    let wkt = wkt.trim_start_matches('\u{feff}').trim();
    let text: String = wkt
        .chars()
        .filter(|char| !char.is_whitespace())
        .map(|char| char.to_ascii_lowercase())
        .collect();
    let geographic = ["geogcs[", "geogcrs[", "geodcrs["]
        .iter()
        .any(|start| text.starts_with(start));
    // The same datum can be counted from another meridian, or in another unit.
    let greenwich = ["primem[", "primemeridian["]
        .iter()
        .flat_map(|keyword| named_numbers(&text, keyword))
        .all(|(_, name, number)| name == "greenwich" && number == Some(0.0));
    let mut angles = named_numbers(&text, "unit[")
        .filter(|(before, name, _)| {
            let other = ["length", "scale", "time", "parametric"];
            !other.iter().any(|kind| before.ends_with(kind)) && !["metre", "meter"].contains(name)
        })
        .peekable();
    let degrees = angles.peek().is_some()
        && angles.all(|(_, name, radians)| {
            let degree = std::f64::consts::PI / 180.0;
            name.starts_with("degree") && radians.is_some_and(|it| (it - degree).abs() < 1e-6)
        });
    if geographic && greenwich && degrees {
        let datum = ["datum[\"", "ensemble[\""]
            .iter()
            .find_map(|start| text.split_once(start)?.1.split('"').next())
            .map(|name| name.replace(['_', '-'], ""));
        match datum.as_deref() {
            Some(
                "dwgs1984"
                | "wgs1984"
                | "wgs84"
                | "worldgeodeticsystem1984"
                | "worldgeodeticsystem1984ensemble",
            ) => return Crs::Wgs84,
            Some("dnorthamerican1983" | "northamericandatum1983" | "nad83") => return Crs::Nad83,
            _ => {}
        }
        // The last code is that of the system. Those before it are of its parts.
        let last = ["authority[\"epsg\",", "id[\"epsg\","]
            .iter()
            .filter_map(|start| text.rfind(start).map(|at| &text[at + start.len()..]))
            .next()
            .map(|code| code.trim_start_matches('"'))
            .and_then(|code| code.split(|char: char| !char.is_ascii_digit()).next());
        if last == Some("4269") {
            return Crs::Nad83;
        }
    }
    Crs::Other(wkt.chars().take(80).collect())
}

/// Each `keyword["name",number` of the text, with what is before it.
fn named_numbers<'a>(
    text: &'a str,
    keyword: &'a str,
) -> impl Iterator<Item = (&'a str, &'a str, Option<f64>)> {
    text.match_indices(keyword).map(move |(at, _)| {
        let inside = text[at + keyword.len()..].trim_start_matches('"');
        let (name, rest) = inside.split_once('"').unwrap_or((inside, ""));
        let number = rest.strip_prefix(',').and_then(|rest| {
            let end = rest.find([',', ']']).unwrap_or(rest.len());
            rest[..end].parse().ok()
        });
        (&text[..at], name, number)
    })
}
