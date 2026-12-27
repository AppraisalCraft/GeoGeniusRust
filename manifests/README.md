# Manifests to start from

Each imports as it is, from the folder that has `manifests` in it: a downloaded release or a
checkout of this repository. The files are downloaded from the
address in the manifest and checked against the digest in it.

| Collection | Release | What it has | Download |
|---|---|---|---|
| [`tx_school_districts`](tx_school_districts/2025.json) | `2025` | 1,016 unified school districts of Texas, from the Census Bureau | 17 MB |
| [`us_neighborhoods`](us_neighborhoods/2018.json) | `2018` | 16,371 neighborhoods in 42 files, from Zillow. They have not been updated since 2018. License: CC BY-SA 3.0 | 21 MB |
| [`us_census`](us_census/2025.json) | `2025` | States, counties, cities and other places, and ZIP code areas (ZCTAs), from the Census Bureau | 769 MB |

```bash
geogenius --root geo --manifests manifests import --collection tx_school_districts --release 2025 --publish
```

ZCTAs are the Census Bureau's approximation of ZIP codes. For some addresses they differ from
the ZIP code that the post office uses.

For the school districts of another state, copy the manifest under a new collection name and
replace the state's FIPS code (`48`) in the address and the source key. The
[importing guide](../docs/guide/importing.md#the-digest-and-size-of-a-file) says how to get
the digest and size of the new file, and has an example with
[FEMA's flood zones](../docs/guide/importing.md#one-layer-of-several-femas-flood-zones).
