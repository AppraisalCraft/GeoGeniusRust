# Operations

## The directory

```
<root>/registry.db           collections, releases, runs, and which release is published
<root>/data/<run id>.ggr     one SQLite file for each import, never changed once finished
<root>/work/<run id>/        temporary files of an import
<root>/locks/<run id>.lock   shows whether an import or a reader is at work
<root>/cache/sha256/<hex>    source files, by digest
```

**Delete nothing in it by hand, except in the cache.** `geogenius gc` removes what is not needed: files of failed,
abandoned and retired imports, and work directories. It leaves alone whatever an import or a
reader is using. The empty files in `locks` stay for good, and `gc` never touches the
cache. A file you delete from the cache while no import runs is downloaded again when it is
needed, or has to be supplied again.

The root must be a local directory. A Windows share (`\\server\share`) is refused. Other network
filesystems are not detected and not supported, because their locks cannot be relied on. The
cache can be elsewhere, with `--cache` or `Layout::with_cache`.

An interrupted `cache add` cleans up after itself, but one that was killed leaves a file
`.adding-...` in the cache, which `gc` does not remove. Delete such files while nothing runs.

To back a catalog up, copy the whole directory while nothing changes it: no import, `publish`,
`rollback`, `retire`, `gc` or `cache add`. A copy made while `retire` or `gc` runs can lack files
that its registry needs.

## From import to publication

1. Import without publishing: `geogenius import --collection us_counties --release 2027`.
2. Look at it: `geogenius status --collection us_counties` has the release id and the counts, with
   `--json` also the metrics of every phase, and `geogenius query ... --release-id <id>` reads it.
3. If you keep [projections](diesel-joins.md#projections), fill them for the new release.
4. Publish: `geogenius publish --collection us_counties --release 2027 --yes`.

Publishing checks the file again and then changes one row. Readers see the old release or the
new one, never a mixture, and those with a snapshot keep the old one until they drop it.

`publish`, `rollback`, `retire` and `gc` only say what they would do unless they get `--yes`.

| Exit code | |
|---|---|
| 0 | Done |
| 1 | It failed |
| 2 | The command line is wrong, or a value that cannot be valid. A key that does not exist is a failure, 1 |
| 3 | The release cannot be imported now; the message says why |
| 130 | Cancelled |

Results go to stdout and everything else to stderr. `--json` is for scripts. Control characters
in names and messages are printed as `\u001b` and the like.

Ctrl-C cancels an import at the next opportunity. Writing out and checking the finished file
cannot be interrupted: with a national release that took about half a minute. Pressing it again
does not help. A process that is killed instead leaves an abandoned run, which can be tried again.

## Going back

`geogenius rollback --collection us_counties --yes` publishes the previous release again. It goes
back one step; a second rollback returns to where you were. The file is checked first, as by
`publish`. To go further back, publish an older release by its key.

## Old releases

```bash
geogenius --root geo retire --collection us_counties --keep 3 --yes
```

This keeps three releases, the published one and the newest others, and deletes the files of the
rest. When none is published, it keeps the three newest. The registry still knows them, and their
release keys cannot be used again. A file that is being read is left for a later `gc`.

If you keep projections, delete their rows for the retired releases yourself. The command and
`Catalog::retire_releases` return which ones those are.

## When something goes wrong

`geogenius check` says whether the root and the cache can be written to, and whether each
release's file is the right one. It does not read the files to the end; that happens on
completion and on publishing.

### An import failed or its process died

`geogenius status` shows the run as `failed`, or as abandoned when its process ended without a
word. Neither affects what readers see. Fix the cause and run `geogenius retry --run <id>`, or
let `geogenius gc --yes` clean up.

### A digest does not match

The file is not the one that was reviewed. Do not change the digest in the manifest of a
release that exists: look at the new file, and write a new manifest with a new release and a
new `release_key` for the source. 

If the message names a file in the cache, first compare that file's SHA-256 with its name. When
they are the same, the file is fine and the size (`bytes`) in the manifest is wrong. When they
differ, the file was damaged: delete it, and supply or download it again.

### When the outcome is unknown

`OutcomeUnknown` and `ImportError::Unrecorded` mean that the disk or the registry failed at the
moment an import ended, so it cannot be said whether the release was completed. Do not guess:
once the disk is in order, `geogenius status --run <id>` has the answer. A run that shows as
abandoned can be tried again.

### An interrupted write

`RecoveryRequired` means that a process died while it wrote to the registry. SQLite repairs
that the next time the catalog is opened for writing, which read-only access
(`Catalog::inspect`, `status`, `query`, and `publish` and the like without `--yes`) cannot do.
Run `geogenius check` once.

## Windows

- Ctrl-Break cancels an import, as Ctrl-C does.
- Windows does not delete a file that is open. Snapshots protect a release's file on every
  platform. A file that another program has open, such as a database browser or a virus
  scanner, is left behind and goes with a later `gc`.

## Known limits

The figures are from one machine (Apple M5, 10 cores, 32 GiB) that other programs kept busy, so
take the times as upper bounds. [Measurements](../measurements.md) has the details.

| | |
|---|---|
| Import of a national release from the real Census files of 2025 and SimpleMaps files (220,333 records and 69,711 boundaries from 853 MB of files), already downloaded | 234 to 336 s, 545 MiB of memory; the release file has 2.8 GiB, and the work directory 3.2 GiB at most |
| Import of a synthetic national release (220,211 records and 69,711 boundaries from 348 MB of files) | 54 to 73 s, up to 1,011 MiB of memory |
| `publish` of the real national release, which checks the whole file first | 22 to 42 s |
| Import of the 42 neighborhood archives of Zillow (16,371 areas), downloads included | 26 s, 72 MB |
| `areas_for_point` on the national release, 99th percentile | 2.0 to 3.1 ms; 6.5 ms in one run on a busy machine, above the goal of 5 ms |
| Join of 10,000 rows with the national release | 3.1 s; 10.4 s in one run on a busy machine, above the goal of 10 s |
| `search_areas` on the national release, median and 99th percentile | 151 and 280 ms, with names that are more alike than real ones |

- Peak memory follows the limits on buffered bytes and the largest shapes, not the amount of
  data: the real release is 2.7 times the size of the synthetic one and needed less. Smaller
  `relate.wave_bytes` and `relate.chunk_bytes` lower it while relating.
- SQLite attaches at most 10 databases to a connection by default, so at most 10 releases can
  take part in one join.
