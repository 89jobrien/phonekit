# fuzz

Fuzz targets for phonekit's parsers of external input, built with
`cargo-fuzz` (libFuzzer). The crate is
`phonekit-fuzz`, excluded from the workspace and never published; it depends on
`phonekit-domain` and `phonekit-infra` by path.

## Targets

| Target              | Parser under test                               |
| ------------------- | ----------------------------------------------- |
| `fuzz_gpx_parse`    | GPS Logger GPX exports (`parse_last_gpx_point`) |
| `fuzz_config_parse` | User-edited legacy config (`parse_config`)      |
| `fuzz_form_parse`   | HTTP form bodies (`parse_form` / `url_decode`)  |
| `fuzz_uptime_parse` | procps `uptime` output (`parse_uptime_output`)  |

## Running

Nightly toolchain required; run from this directory:

```sh
cargo +nightly fuzz run fuzz_gpx_parse -- -max_total_time=60
```

## Corpus policy

Seeds live in `corpus/<target>/` and are **permanent**: a crashing input is
minimised into the corpus plus a regression test (domain unit test or
`crates/phonekit/tests/regression.rs`), never deleted. `corpus/fuzz_gpx_parse/`
currently holds one `crash-*` input from a past run.

## CI

`.github/workflows/fuzz.yml` runs short 30-second sessions per target on a nightly
schedule (`17 5 * * *`), on every push to `develop`, and on demand; crash artifacts and
grown corpora are uploaded when a run fails. The budget is deliberately small:
crash-freedom is table stakes, not proof.
