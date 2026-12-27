//! Conversion by GDAL's `ogr2ogr` program.

use std::fs::File;
use std::io::{ErrorKind, Read, Seek, SeekFrom};
use std::path::Path;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::Duration;

const LOG_BYTES: u64 = 4096;

/// Convert `input` to GeoJSON in WGS 84, one feature on each line. `program` is a parameter for
/// the tests.
pub(super) fn convert(
    program: &str,
    input: &Path,
    output: &Path,
    cancelled: &(dyn Fn() -> bool + Sync),
) -> Result<(), String> {
    // A file rather than a pipe, which would block the program when nobody reads it.
    let log = output.with_extension("log");
    let file = File::create(&log).map_err(|error| error.to_string())?;
    let errors = file.try_clone().map_err(|error| error.to_string())?;
    let child = Command::new(program)
        // Or else GDAL goes by the content, and some formats can name other files to read.
        .args(["-if", "ESRI Shapefile"])
        .args(["-f", "GeoJSONSeq", "-t_srs", "EPSG:4326", "-lco", "RS=NO"])
        .args([output, input])
        .stdin(Stdio::null())
        .stdout(file)
        .stderr(errors)
        .spawn()
        .map_err(|error| match error.kind() {
            ErrorKind::NotFound => "ogr2ogr was not found on the search path; install GDAL to \
                                    stage shapefile artifacts"
                .to_string(),
            _ => format!("ogr2ogr could not be started: {error}"),
        })?;
    let status = wait(Running(child), cancelled)?;
    if status.success() {
        return Ok(());
    }
    let code = status
        .code()
        .map_or("without a status".into(), |code| code.to_string());
    let said = last_of(&log).unwrap_or_default();
    Err(format!("ogr2ogr exited {code}: {}", said.trim()))
}

/// Does not outlive its import.
struct Running(Child);

impl Drop for Running {
    fn drop(&mut self) {
        if !matches!(self.0.try_wait(), Ok(Some(_))) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}

fn wait(mut child: Running, cancelled: &(dyn Fn() -> bool + Sync)) -> Result<ExitStatus, String> {
    loop {
        if let Some(status) = child.0.try_wait().map_err(|error| error.to_string())? {
            return Ok(status);
        }
        if cancelled() {
            return Err("the import was cancelled".into());
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn last_of(log: &Path) -> std::io::Result<String> {
    let mut file = File::open(log)?;
    let size = file.metadata()?.len();
    file.seek(SeekFrom::Start(size.saturating_sub(LOG_BYTES)))?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Instant;
    use tempfile::TempDir;

    /// A program that runs these lines.
    fn program(dir: &TempDir, unix: &str, windows: &str) -> String {
        let path: PathBuf;
        if cfg!(windows) {
            path = dir.path().join("fake.cmd");
            std::fs::write(&path, format!("@echo off\r\n{windows}\r\n")).unwrap();
        } else {
            path = dir.path().join("fake");
            // Written by another process. A file this one had open for writing could be inherited
            // by what another test starts, and Linux runs no file that is open for writing.
            let written = Command::new("sh")
                .args([
                    "-c",
                    r#"printf '%s\n' '#!/bin/sh' "$1" > "$0" && chmod 755 "$0""#,
                ])
                .arg(&path)
                .arg(unix)
                .status()
                .unwrap();
            assert!(written.success());
        }
        path.to_str().unwrap().into()
    }

    #[test]
    fn runs_the_command_of_the_elixir_version_for_shapefiles_only() {
        let dir = TempDir::new().unwrap();
        let program = program(
            &dir,
            r#"for last; do :; done; printf '%s\n' "$@" > "$last""#,
            // The tenth argument can only be reached by shifting, which leaves %* alone.
            "shift\r\nshift\r\n(for %%a in (%*) do @echo %%~a) > %8",
        );
        let (input, output) = (dir.path().join("in.shp"), dir.path().join("out"));
        convert(&program, &input, &output, &|| false).unwrap();
        // The program wrote its arguments to the last one, which is the input.
        let said = std::fs::read_to_string(&input).unwrap();
        let (output, input) = (output.to_str().unwrap(), input.to_str().unwrap());
        let expected = [
            "-if",
            "ESRI Shapefile",
            "-f",
            "GeoJSONSeq",
            "-t_srs",
            "EPSG:4326",
            "-lco",
            "RS=NO",
            output,
            input,
        ];
        assert_eq!(said.lines().map(str::trim).collect::<Vec<_>>(), expected);
    }

    #[test]
    fn a_missing_program_is_reported_by_name() {
        let dir = TempDir::new().unwrap();
        let output = dir.path().join("out");
        let error = convert("no-such-program-49152", &output, &output, &|| false).unwrap_err();
        assert_eq!(
            error,
            "ogr2ogr was not found on the search path; install GDAL to stage shapefile artifacts"
        );
    }

    #[test]
    fn a_failure_has_the_status_and_what_was_said() {
        let dir = TempDir::new().unwrap();
        let lines = "echo cannot open it >&2\nexit 3";
        let program = program(&dir, lines, "echo cannot open it >&2\r\nexit /b 3");
        let output = dir.path().join("out");
        let error = convert(&program, &output, &output, &|| false).unwrap_err();
        assert_eq!(error, "ogr2ogr exited 3: cannot open it");
    }

    #[test]
    fn cancelling_kills_it() {
        let dir = TempDir::new().unwrap();
        let started = dir.path().join("started");
        let program = program(
            &dir,
            &format!("echo $$ > '{}'; exec sleep 60", started.display()),
            &format!(
                "echo 1 > \"{}\"\r\nping -n 60 127.0.0.1 > nul",
                started.display()
            ),
        );
        let output = dir.path().join("out");
        let cancel = AtomicBool::new(false);
        std::thread::scope(|scope| {
            let convert = scope.spawn(|| {
                convert(&program, &output, &output, &|| {
                    cancel.load(Ordering::SeqCst)
                })
            });
            while std::fs::read_to_string(&started).map_or(0, |text| text.trim().len()) == 0 {
                assert!(!convert.is_finished());
                std::thread::sleep(Duration::from_millis(5));
            }
            let since = Instant::now();
            cancel.store(true, Ordering::SeqCst);
            let error = convert.join().unwrap().unwrap_err();
            assert_eq!(error, "the import was cancelled");
            assert!(since.elapsed() < Duration::from_secs(2));
        });
        #[cfg(unix)]
        {
            let pid = std::fs::read_to_string(&started).unwrap();
            let alive = Command::new("kill")
                .args(["-0", pid.trim()])
                .stderr(Stdio::null())
                .status()
                .unwrap();
            assert!(!alive.success());
        }
    }
}
