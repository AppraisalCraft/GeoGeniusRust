# Plan 1 handoff

Plan 1 is finished except for one owner step. Plans 2–4 have not been started.

- Branch: `plan-1-foundation`
- Draft pull request: https://github.com/AppraisalCraft/GeoGeniusRust/pull/1

## Done

Tasks 1–11, except Task 3 Step 5. The full-scale Task 11 rebuild took 10 min 55 s with a peak of 2.65 GB, within the limits of 48 minutes and 4 GB. The synthetic generator had to be corrected first, because it did not build the workload plan 1 describes. Numbers, causes and limits are in `docs/measurements.md`.

## Open owner step

Task 3 Step 5: record PostGIS tier B with `conformance/record.sql`. Nothing else in the plans depends on it. Until tier B is recorded and green, claim agreement with tier A only. The `golden-postgis` CI job fails until then.

## Platforms

CI passed on Linux, Windows and macOS at commit `77e733e`. See the CI section of `docs/measurements.md`.

## Next

Plan 2 starts only after the owner has read these results.
