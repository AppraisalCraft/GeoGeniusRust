mod support;

use serde_json::json;
use support::Site;
use support::library::fixture::demo;

fn serving() -> Site {
    let site = Site::new();
    site.serve(&demo(), &["r1"]);
    site
}

/// `query points` on a file with this text.
fn points(site: &Site, text: &str, args: &str) -> support::Ran {
    let file = site.dir.path().join("sales.csv");
    std::fs::write(&file, text).unwrap();
    let mut command = site.command("query points");
    support::Ran::of(
        command
            .arg(file)
            .args(args.split_whitespace())
            .output()
            .unwrap(),
    )
}

#[test]
fn each_row_gets_the_areas_it_is_in() {
    let site = serving();
    // As Excel saves it, and with a comma, a quote and a line break within a value.
    let text = "\u{feff}id,Address,Latitude,Longitude\r\n\
                1,\"1 Main St, \"\"Rear\"\"\r\nUnit 2\",0.7,0.7\r\n\
                2,Border,0.7,2\r\n\
                3,Far away,50,50\r\n";
    let ran = points(&site, text, "--type county --type place").exits(0);
    assert_eq!(
        ran.out,
        "id,Address,Latitude,Longitude,geo_county,geo_county_key,geo_place,geo_place_key\n\
         1,\"1 Main St, \"\"Rear\"\"\r\nUnit 2\",0.7,0.7,West County,census:county:001,Springfield,census:place:100\n\
         2,Border,0.7,2,West County; East County,census:county:001; census:county:002,Lineville,census:place:200\n\
         3,Far away,50,50,,,,\n"
    );
    ran.complains("rows: 3, in an area: 2, read from: demo/r1");
}

#[test]
fn without_types_there_are_columns_for_all_that_were_found() {
    let site = serving();
    let text = "lon,lat\n3.5,0.2\n0.7,0.7\n";
    let ran = points(&site, text, "--lon-column lon --lat-column lat").exits(0);
    let header = ran.out.lines().next().unwrap();
    assert_eq!(
        header,
        "lon,lat,geo_state,geo_state_key,geo_county,geo_county_key,geo_place,geo_place_key"
    );
}

#[test]
fn within_keeps_only_the_rows_inside_an_area() {
    let site = serving();
    let text = "id,longitude,latitude\n1,0.7,0.7\n2,3.5,0.2\n3,2,0.1\n4,,\n";
    let ran = points(&site, text, "--within census:county:002 --type county").exits(0);
    let ids: Vec<_> = ran.out.lines().skip(1).map(|line| &line[..1]).collect();
    assert_eq!(ids, ["2", "3"]);
    let ran = ran.complains("rows: 4, inside census:county:002: 2");
    ran.complains("without usable coordinates: 1 (line 5)");
    points(&site, text, "--within census:county:009")
        .exits(1)
        .complains("census:county:009 has no boundary in what is published");
}

#[test]
fn rows_without_usable_coordinates_are_kept_and_reported() {
    let site = serving();
    let text = "id,longitude,latitude\n1,0.7,0.7\n2,,\n3,n/a,1\n4,1,95\n5,1\n";
    let ran = points(&site, text, "--type county").exits(0);
    let rows: Vec<_> = ran.out.lines().skip(2).collect();
    assert_eq!(rows, ["2,,,,", "3,n/a,1,,", "4,1,95,,", "5,1,,,"]);
    ran.complains("without usable coordinates: 4 (lines 3, 4, 5, 6)");
    // As when the two columns are the wrong way round.
    points(&site, "longitude,latitude\n30.2,-97.7\n", "")
        .exits(2)
        .complains("no row has usable coordinates in the columns longitude and latitude");
}

#[test]
fn files_that_could_be_misread_are_refused() {
    let site = serving();
    for (text, complaint) in [
        (
            "id,lng,lat\n1,2,3\n",
            "there is no column longitude; the columns are: id, lng, lat",
        ),
        (
            "longitude,LONGITUDE,latitude\n1,2,3\n",
            "there are several columns longitude",
        ),
        (
            "a,longitude,latitude\n1 Main St, Rear,0.7,0.7\n",
            "line 2: it has 4 values for 3 columns",
        ),
        ("longitude,latitude,a\n1,1,\"open\n", "is not closed"),
        (
            "longitude,latitude,geo_county\n1,1,x\n",
            "there is a column geo_county already",
        ),
        ("", "it is empty"),
    ] {
        points(&site, text, "").exits(2).complains(complaint);
    }
    let file = site.dir.path().join("latin.csv");
    std::fs::write(&file, b"longitude,latitude,a\n1,1,Pe\xf1a\n").unwrap();
    let mut command = site.command("query points");
    support::Ran::of(command.arg(file).output().unwrap())
        .exits(2)
        .complains("line 2: it is not UTF-8 text; in Excel, save it as \"CSV UTF-8\"");
}

#[test]
fn output_goes_to_a_new_file() {
    let site = serving();
    let file = site.dir.path().join("tagged.csv");
    let text = "longitude,latitude\n0.7,0.7\n";
    let args = format!("--type place --output {}", file.display());
    assert_eq!(points(&site, text, &args).exits(0).out, "");
    let written = std::fs::read_to_string(&file).unwrap();
    assert_eq!(
        written,
        "longitude,latitude,geo_place,geo_place_key\n0.7,0.7,Springfield,census:place:100\n"
    );
    points(&site, text, &args).exits(1).complains("tagged.csv");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), written);
}

#[test]
fn two_columns_with_one_name_stay_two() {
    let site = serving();
    let text = "id,id,longitude,latitude\n7,8,0.7,0.7\n";
    let ran = points(&site, text, "--type place").exits(0);
    assert!(
        ran.out.contains("\n7,8,0.7,0.7,Springfield,"),
        "{}",
        ran.out
    );
    // An object has only one value for a name.
    points(&site, text, "--json")
        .exits(2)
        .complains("there are several columns id, which --json cannot show");
}

#[test]
fn json_has_the_whole_answer_for_each_row() {
    let site = serving();
    let text = "id,longitude,latitude\n7,0.7,0.7\n8,,\n";
    let found = points(&site, text, "--type county --json").exits(0).json();
    assert_eq!(found[0]["line"], 2);
    assert_eq!(
        found[0]["row"],
        json!({"id": "7", "longitude": "0.7", "latitude": "0.7"})
    );
    assert_eq!(found[0]["areas"][0]["area_key"], "census:county:001");
    assert_eq!(found[0]["areas"][0]["release_key"], "r1");
    assert_eq!(found[1]["areas"], json!([]));
}
