# Conformance with the Elixir version

The Elixir version of GeoGenius asserts its behaviour in 34 pgTAP files, with 818 assertions at
commit `1ef4a47`. This directory says what became of each one.

- `inventory.tsv`: one row per assertion.
- `vectors/*.json`: the assertions that are data here, one file per area of behaviour.
- `golden/`: reference numbers for geometry and name search. See its own README.

`crates/geogenius/tests/conformance.rs` runs the vectors and checks the inventory:

```sh
cargo test -p geogenius --test conformance -- --nocapture
```

With `--nocapture` it prints the case count per file and the totals per disposition. It needs no
database and no optional feature.

## The inventory

Three columns separated by tabs, without a header: source file, line, disposition. The line is
where the assertion's own `SELECT is(`, `SELECT throws_ok(` and so on begins at that commit.
`test_required_arguments.sql` makes 96 of its assertions from a table, so those rows have the lines
of the table's entries.

| Disposition | Meaning | Rows |
|---|---|---|
| `vector` | A case with this source and line is in `vectors/` | 166 |
| `rust-test <name>` | The named Rust test covers it | 333 |
| `differs <section>` | A deliberate difference that this section of the design describes; where Rust has something to assert instead, a vector or a Rust test does | 16 |
| `not-ported <reason>` | Nothing here to assert, for the reason given: mostly mechanics that only Postgres has | 303 |

The test fails when an assertion has no row, a `vector` row has no case or a case no row, a named
test or section does not exist, or a reason is missing. It cannot tell whether a named test really
covers the assertion: that was read by hand.

## The vectors

| File | Source under `test/pgtap/` | Cases |
|---|---|---|
| `cascade.json` | `resolution/test_cascade.sql` | 16 |
| `hierarchy.json` | `read/test_hierarchy.sql` | 9 |
| `identity.json` | `catalog/test_identity.sql` | 4 |
| `lookup.json` | `resolution/test_lookup.sql` | 10 |
| `official_name.json` | `catalog/test_official_name.sql` | 9 |
| `parent_scoping.json` | `resolution/test_parent_scoping.sql` | 5 |
| `publication.json` | `publication/test_lifecycle.sql` | 10 |
| `registration.json` | `import/test_exact_registration.sql` | 30 |
| `result_limit.json` | `read/test_result_limit.sql` | 6 |
| `retry.json` | `import/test_exact_retry.sql` | 27 |
| `seeded_reads.json` | `read/test_seeded_reads.sql` | 9 |
| `spatial.json` | `resolution/test_spatial.sql` | 18 |
| `verification.json` | `invariants/test_lifecycle_invariants.sql` | 13 |

A file names its `source` and has an optional `setup` (steps) and its `cases`. Each file runs
against one new catalog. What a case's steps do stays for the cases after it, as in a pgTAP file.
A name that the format does not have is an error.

```json
{ "line": 7, "name": "an interior point matches both nested areas",
  "steps": [],
  "call": { "read": "areas_for_point", "lon": 0.25, "lat": 0.25 },
  "expect": { "count": 2 } }
```

A case without a `call` is judged on what its last step came to.

**Steps** (`op`): `complete`, `begin`, `fail`, `retry`, `publish`, `rollback`, `retire`, `gc`.
`complete` does all the work of a run: of the one in progress, if a `begin` or `retry` left one, or
else of a new one. A `note` makes the manifest a different one. A refused `begin` or `retry` must
leave the registry and every file as they were; the runner checks this for every such step.

No step changes a completed release, because nothing in the library can. Where a pgTAP file updates
rows after publishing, the vector completes a release from a fixture that is already in that state.

**Fixtures** are the named releases in `crates/geogenius/tests/support/vector_fixtures.rs`. All are
synthetic.

**Calls**: a `read` is a read of a snapshot, with its options and a `filter`; `limit` absent is the
default of 50, and `null` is no limit. A `lifecycle` call is one of `published_release`,
`release_at`, `releases`, `runs`, `inspect_release`.

**Expectations**: `count`; `keys` in order, or `keys_unordered`; `rows`, in order, each with only the
fields it is about; `error_contains`; `candidate_error`; the lifecycle facts `release`, `previous`,
`retired`, `events`, `status`, `failures`; and `numbers` about the first row. A number is `gt`, `gte`
or `approx`, and an `approx` has a `class`: `distance`, `area`, `intersection_area`, `coverage`
(which also needs `denominator_m2`) or `score`. The classes are the tolerances of section 8.5 of the
design.
