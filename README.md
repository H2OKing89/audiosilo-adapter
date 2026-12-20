# audiosilo-adapter

A metadata provider for [audible-rs](https://github.com/mkb79/audible-rs)
that reads the [AudioSilo Meta](https://meta.audiosilo.app) catalogue. Given
title ASINs and an Audible marketplace, it looks up the matching AudioSilo
recording and returns its descriptive fields (title, credits, series, runtime,
…) as an audible-rs `Record`.

This is a third-party crate. It is not affiliated with or endorsed by Audible,
AudioSilo or the audible-rs project. It reads public catalogue data only: it
never accesses an Audible account and never changes library records.

## Status and compatibility

Experimental. audible-rs's clean-architecture rewrite has pre-release
interfaces, and this crate follows one pinned revision of it.

| audiosilo-adapter | audible-rs rev | audible-rs version | AudioSilo API |
|---|---|---|---|
| 0.1.0 | `797911b` | 0.1.0-alpha.13 | v1 (OpenAPI 1.0.0) |

Tested on stable Rust only; no minimum supported Rust version is declared.

## Requirements

- Read access to the audible-rs clean-architecture rewrite. At the pinned
  revision it is hosted only at
  `https://gitlab.hackitall.de/mkb79/audible-rs-clean-architecture.git`,
  which requires a login; the public GitHub repository does not contain it.
  Without access, Cargo cannot fetch the dependency and the crate does not
  build. With a token, for example:

  ```sh
  export CARGO_NET_GIT_FETCH_WITH_CLI=true
  git config --global url."https://oauth2:${TOKEN}@gitlab.hackitall.de/".insteadOf "https://gitlab.hackitall.de/"
  ```

- A Tokio runtime with the IO and time drivers enabled (for example
  `tokio::runtime::Builder::new_current_thread().enable_all()`). Without
  them, Tokio panics on the first request.

## Installation

```toml
[dependencies]
audible-rs = { git = "https://gitlab.hackitall.de/mkb79/audible-rs-clean-architecture.git", rev = "797911b", default-features = false }
audiosilo-adapter = { git = "https://gitlab.qking.dev/H2OKing/audiosilo-adapter.git", tag = "v0.1.0" }
tokio = { version = "1", features = ["rt"] }
```

Pin the adapter to a tag, and pick the tag whose `AUDIBLE_RS_REV` matches
your audible-rs `rev` (see the compatibility table). An unpinned git
dependency follows the default branch, so a later `cargo update` could move
the adapter to another audible-rs revision and cause the error described
below.

`tokio` is for the runtime in the usage example (`rt-multi-thread` works
too). The adapter already enables Tokio's timer, and reqwest its IO; the
runtime must still switch both drivers on with `enable_all()`.

The adapter itself depends only on `audible-application` and `audible-domain`
from that repository. A host that uses the `audible-rs` facade, as above for
`installation::CallBudget`, builds the facade's dependencies (SQLite,
Tantivy, audible-rs's HTTP adapter) anyway. A host that needs only the
`Provider` trait can depend on those two crates directly, with the same URL
and `rev`.

## Matching your audible-rs version

Cargo identifies a git dependency by its URL *and* the exact `rev` string.
`rev = "797911b"` and `rev = "797911bdcc51cac053157c1b0ebaf3f2d222f782"`
name the same commit but are two different sources, so Cargo would build two
copies of `audible_application`, and the adapter would not implement *your*
copy's `Provider` trait. The symptom is:

```text
error[E0277]: the trait bound `AudioSilo: Provider` is not satisfied
note: there are multiple different versions of crate `audible_application` in the dependency graph
```

Write the dependency exactly as above: the same URL and `rev = "797911b"`
(also exported as `audiosilo_adapter::AUDIBLE_RS_REV`). The same applies if
you depend on `audible-application` or `audible-domain` directly.

To build against a local checkout (or, untested, another revision), patch all
three crates to the same path in your top-level `Cargo.toml`:

```toml
[patch."https://gitlab.hackitall.de/mkb79/audible-rs-clean-architecture.git"]
audible-rs = { path = "../audible-rs" }
audible-application = { path = "../audible-rs/src/application" }
audible-domain = { path = "../audible-rs/src/domain" }
```

A `[patch]` that points at the same git URL with another `rev` is rejected by
Cargo; use a path.

## Usage

Bind the provider as a custom source of a profile and read titles with a
deadline. The profile name given to `Profiled::new` must match the one given
to `Sources::new`, or `bind` returns `Issue::Denied`.

```rust,no_run
use audible_rs::{
    application::{
        account::identity::Profiled,
        deadline::Deadlines,
        library::details::{Key, sources::{Selection, Sources}},
    },
    domain::marketplace::require,
    installation::CallBudget,
};
use audiosilo_adapter::{AudioSilo, SELECTION_ID};
use std::time::Duration;

# fn main() -> Result<(), Box<dyn std::error::Error>> {
let runtime = tokio::runtime::Builder::new_current_thread()
    .enable_all()
    .build()?;
runtime.block_on(async {
    let selection = Selection::Custom(SELECTION_ID.into());
    let mut sources = Sources::new("my-profile", require("us")?)?;
    sources.bind(
        selection.clone(),
        Profiled::new("my-profile", AudioSilo::new()?),
    )?;
    let budget = CallBudget::new(Duration::from_secs(15), None);
    let keys = [Key::Title("B0CJWTXLPJ".into())];
    let snapshot = sources.read(selection, &keys, budget.next()).await?;
    println!("complete: {}", snapshot.report.complete());
    for entry in &snapshot.report.entries {
        match &entry.result {
            Ok(record) => println!("{}: {:?}", entry.requested.asin(), record.fields.title),
            Err(issue) => println!("{}: {issue}", entry.requested.asin()),
        }
    }
    Ok::<(), Box<dyn std::error::Error>>(())
})
# }
```

`examples/lookup.rs` is a runnable version:
`cargo run --example lookup -- us B0CJWTXLPJ` (add `--unlisted` for
`RegionPolicy::Unlisted`).

## Configuration

`AudioSilo::new()` uses the defaults; `AudioSilo::builder()` changes them:

| Option | Default | Meaning |
|---|---|---|
| `origin(url)` | `https://meta.audiosilo.app` | AudioSilo deployment. `https` with no path, query or fragment (a trailing `/` is ignored); plain `http` only for `localhost`, `127.0.0.1` and `[::1]`. |
| `user_agent(text)` | `audiosilo-adapter/<version>` | `User-Agent` of every request. |
| `descriptions(bool)` | `true` | `false` leaves `Fields::description` unset (see "Data source and licensing"). |
| `region_policy(policy)` | `RegionPolicy::Listed` | Which region listings prove the marketplace (see below). |

`build()` returns a `BuildError` for an unacceptable origin or user agent.
The HTTP client follows no redirects and gives up connecting after 10
seconds; the caller's deadline bounds every request, including its body.

## Behaviour

For each title ASIN the adapter calls `GET /api/v1/lookup?asin=…`, which
names a work and one of its recordings, then `GET /api/v1/works/{id}`. Up to
four keys are processed at once, and each work is fetched once per call even
if several requested editions belong to it. There are no retries.

AudioSilo's lookup is not region-aware, so the adapter checks the marketplace
itself: the recording that lookup named must list the requested ASIN under
the marketplace's region code. AudioSilo uses the same eleven codes as
audible-rs (`us`, `uk`, `de`, …; `uk`, not `gb`). audible-rs's own checks
compare only the market and key a provider reports, so this check is the only
evidence that the data belongs to the requested marketplace.

AudioSilo's region lists can be incomplete. The German edition of
*Der Astronaut* (ASIN `3837155668`) is listed only under `uk` and `us`, so a
`de` request gets `Mismatch` under the default `RegionPolicy::Listed`.
`RegionPolicy::Unlisted` also accepts the recording lookup named when it
lists this exact ASIN only under other regions and lists no ASIN at all for
the requested region.

| Situation | Result |
|---|---|
| Exact match: lookup's recording lists the ASIN for the region | `Ok(Record)` |
| Episode key | `Err(Mismatch)`: episodes are not supported; AudioSilo does not establish episode identity |
| ASIN is not exactly 10 uppercase ASCII letters or digits | `Err(Invalid)` for that key, no request (lookup is case-sensitive). Keys that audible-rs itself rejects (empty, surrounding whitespace, a comma) make the whole read fail with `Invalid` before the provider runs |
| Lookup `404` with AudioSilo's JSON error envelope | `Err(Missing)`: not in the catalogue, which says nothing about Audible; `report.complete()` stays true |
| Any other `404` (for example an HTML page) | `Err(Unavailable)` for that key |
| `200` that is not `application/json`, not a JSON object, or larger than 2 MiB | `Err(Malformed)` for that key |
| `400` | `Err(Malformed)` for that key |
| `500` or any other unexpected status | `Err(Unavailable)` for that key; the batch continues |
| `429`, `503`, a connection or transport error, or a timeout before the deadline | The batch stops: `fetch` returns `Unavailable`, rows already recorded stay, the rest are reported with `report.interrupted == Some(Unavailable)`. `Retry-After` is not honoured; retrying is the caller's decision |
| Deadline passed before or during a request | The batch stops with `Expired` |
| Lookup answer without a valid work id or recording id | `Err(Malformed)`; an empty recording id gives `Err(Mismatch)` |
| Work `404` after a successful lookup (inconsistent snapshot) | `Err(Unavailable)` |
| Work `301` (retired slug) | The JSON body's `redirect` slug (`[A-Za-z0-9_-]+`) is fetched once on the same origin; an invalid slug gives `Err(Malformed)`, a second `301` or a `301` without a JSON body `Err(Unavailable)`. `Location` is never followed |
| Work `id` differs from the slug fetched | `Err(Mismatch)` |
| `recordings` is `null`, or no recording lists the ASIN for the region | `Err(Mismatch)` (`Unlisted` may accept, see above) |
| `recordings` missing, or neither an array nor `null` | `Err(Malformed)` |
| The ASIN is listed for the region on a different recording than lookup named | `Err(Mismatch)` (conservative) |
| Several recordings list the ASIN for the region, or lookup's recording id occurs twice | `Err(Duplicate)` |

`Record::revision` is `audiosilo:{work_id}/{recording_id}` as UTF-8 bytes:
opaque evidence of which AudioSilo work and recording were matched.

## Field mapping

| `Fields` member | AudioSilo source | Notes |
|---|---|---|
| `title`, `subtitle` | work | |
| `description` | work `description` | The core record's field (CC0-1.0 per AudioSilo's API); omitted with `descriptions(false)`. The CC BY-SA `community_description` is not mapped |
| `language` | recording `language`, else work `language` | The work's is a BCP 47 tag (`en`, `de`); Audible-sourced records may use other spellings |
| `publisher` | recording `publisher` | Publisher of record; may differ from the imprint your marketplace shows |
| `release_date` | recording `release_date` | Passed through: `YYYY`, `YYYY-MM` or `YYYY-MM-DD` |
| `runtime` | recording `runtime_min` | `Runtime::Minutes` when it is an integer |
| `isbn` | recording `isbn` | Only when the list has exactly one entry |
| `authors` | work `authors` | `role` is `None`; translators may appear here, because AudioSilo does not expose credit roles |
| `narrators` | recording `narrators` | `role` is `None`. AudioSilo's order, which is not necessarily billing order (multi-narrator recordings may be alphabetical) |
| `series` | work `series` | `position` is AudioSilo's text (`"2"`, `"2.5"`, `"1-3.5"`); `sort` is `None`. Variant reading orders (`ordering_of`) are kept in AudioSilo's order, after every primary series |
| `images` | recording `cover_url` | Key `"cover"`; only `https` URLs with a host and no credentials, returned in their parsed, normalised form |
| `publication`, `contributors`, `categories`, `rating`, `rating_count` | — | Not mapped. Genres are AudioSilo's own slugs, not Audible category ladders |

`publisher`, `release_date`, `runtime`, `isbn` and `images` describe the
AudioSilo recording as a whole and are the same for every regional ASIN it
lists. They may not match what the requested marketplace shows: `isbn`, for
example, can be another marketplace's identifier, and `release_date` the
recording's first release rather than this ASIN's.

Contributor and series `id`s are AudioSilo slugs (resolvable at
`/api/v1/people/{id}` and `/api/v1/series/{id}`), not Audible ASINs. Explicit
empty strings and credits without a name are kept, following the `Fields`
convention that `None` means unstated.

## Data source and licensing

The data comes from AudioSilo Meta (<https://meta.audiosilo.app>, source at
<https://github.com/kodestar/audiosilo-meta>). Its factual core (works,
recordings, people, series) is dedicated to the public domain under
CC0-1.0, and every field this adapter maps comes from that core.

The mapped `description` is the core work record's own `description`
field, which AudioSilo's API documents as part of the CC0 record
(community-written, never a publisher blurb). AudioSilo also serves a
separate CC BY-SA 4.0 text, `community_description`, from its community
layer; the adapter does not read it. AudioSilo's
[LICENSING.md](https://github.com/kodestar/audiosilo-meta/blob/main/LICENSING.md)
lists "work descriptions" under CC BY-SA 4.0; that refers to the community
layer. `descriptions(false)` leaves `description` unset for hosts that do
not want community-written text, or that prefer not to rely on this
labelling.

Cover URLs point at third-party images that AudioSilo does not license;
apply your own policy before fetching or showing them.

This crate's code is MIT-licensed (see `LICENSE`).

## Privacy

Only the requested ASINs, and the work ids AudioSilo returns, are sent to the
configured origin, with the configured `User-Agent`. No credentials, profile
names or library data are sent.

## Rate limits

The public deployment allows 100 requests per second per client address
with a burst of 400 (an IPv6 client counts as its /64), and answers `429`
beyond that. Each key costs up to two requests (three after a retired-slug
redirect); the adapter keeps at most four requests in flight, does not retry,
and stops the batch on `429` or `503`.

## Testing

- `cargo test --locked` runs the offline tests against a local fixture
  server, plus this README's example as a doctest (compiled, not run).
- `cargo test --locked --test live_audiosilo -- --ignored` queries the live
  catalogue; it depends on AudioSilo being reachable and its sample records
  staying as they are.
- `cargo run --locked --example lookup -- us B0CJWTXLPJ` prints a live
  lookup.
- CI runs formatting, Clippy, tests, Rustdoc, and security checks for merge
  requests, default-branch pushes, and protected release tags. Rust jobs need
  the protected, masked CI/CD variable `AUDIBLE_RS_TOKEN` with read-only access
  to the pinned private dependency.
- Full MR verification runs on a maintainer-owned `codex/*` branch targeting
  protected `main`. GitLab makes the protected token available only on trusted
  refs. For contributions from forks, review the proposed code before bringing
  it into a maintainer branch for full verification.
- The `live` job queries the live catalogue on a weekly protected-`main`
  schedule with `LIVE_SCHEDULE=true`, or manually on a protected ref.
  Renovate uses its own protected schedule with `RENOVATE_SCHEDULE=true`
  and a separate `RENOVATE_TOKEN`.


## Versioning

The crate stays on 0.x. The minor version goes up whenever the pinned
audible-rs revision or the public API changes; the patch version for mapping
and behaviour fixes. See `CHANGELOG.md`.
