# Changelog

All notable changes to this crate are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/); the crate stays on
0.x (see "Versioning" in the README).

## [0.1.0] - Unreleased

First release, built against audible-rs rev `797911b` (0.1.0-alpha.13) and
AudioSilo API v1.

### Added

- `AudioSilo`, an audible-rs metadata `Provider` that looks up title ASINs
  with `GET /api/v1/lookup` and reads the work with `GET /api/v1/works/{id}`.
- `Builder` with `origin` (https, or http on loopback only), `user_agent`
  (default `audiosilo-adapter/<version>`), `descriptions` (opt out of the
  work's `description`; AudioSilo's CC BY-SA `community_description` is
  never read) and `region_policy`.
- `RegionPolicy::Listed` (default) and `RegionPolicy::Unlisted`, which also
  accepts lookup's recording when AudioSilo lists the ASIN only under other
  regions and nothing under the requested one.
- Constants `DEFAULT_ORIGIN`, `SELECTION_ID` and `AUDIBLE_RS_REV`; opaque
  `BuildError`.
- Field mapping: title, subtitle, description, language, publisher, release
  date, runtime (minutes), ISBN (when exactly one), authors, narrators,
  series and an `https` cover image (without credentials, returned as
  parsed). Explicit empty values and nameless credits are kept.
  `Record::revision` is `audiosilo:{work}/{recording}`.
- Behaviour: ASINs that are not 10 uppercase letters or digits are `Invalid`
  without a request; only a JSON `404` from lookup is `Missing`; `429`, `503`
  and transport failures stop the batch with `Unavailable`; other failures
  affect only their key; a retired work slug (`301`) is followed once by its
  JSON body; a work without a `recordings` array (or `null`) is
  `Malformed`; episodes are reported as `Mismatch` (not supported).
- Up to four keys in flight per call; each work document is fetched once per
  call. Bodies are capped at 2 MiB; redirects are never followed by the HTTP
  client; every request is bounded by the caller's deadline.
- Offline fixture tests, ignored live tests, `examples/lookup.rs` and CI.
