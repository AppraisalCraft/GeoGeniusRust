# Plan 1 handoff

Plan 1 is finished and merged. Plans 2–4 have not been started.

- Branch: `plan-1-foundation`
- Merged pull request: https://github.com/AppraisalCraft/GeoGeniusRust/pull/1

## Done

Tasks 1–11. The full-scale Task 11 rebuild takes 26 s with a peak of 2.66 GB, within the limits of 48 minutes and 4 GB. The synthetic generator had to be corrected first, because it did not build the workload plan 1 describes. Numbers, causes and limits are in `docs/measurements.md`.

## PostGIS comparison

Tier B is recorded and every comparison passes, apart from the differences the spec states. See `conformance/golden/README.md`.

## Platforms

CI passed on Linux, Windows and macOS at commit `f8e357b`: https://github.com/AppraisalCraft/GeoGeniusRust/actions/runs/51980437198. See the CI section of `docs/measurements.md`.

## Next

Plan 2 starts only after the owner has read these results.
