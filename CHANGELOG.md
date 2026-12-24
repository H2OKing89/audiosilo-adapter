# Changelog

All notable changes to this crate are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/); the crate stays on
0.x (see "Versioning" in the README).

## [Unreleased]

### Changed

- The README installs the crate from its public mirror on
  [GitHub](https://github.com/H2OKing89/audiosilo-adapter). The tags are the same.

## [0.3.0] - 2026-12-23

Built against audible-rs rev `e46607a` (0.1.0-alpha.13). Hosts on `baf3ef9`
stay on 0.2.0.

### Changed

- Every ASIN that a recording lists is reported, also when a region has
  several. Asking for another ASIN of such a region is now a `Conflict` in
  `Binding::read` (was `Suggestion`); `details::get` still reports `Mismatch`.
- `Regions::Listings` is `exhaustive`: the API returns every listing AudioSilo
  has. If the requested region lists no ASIN at all, audible-rs now reports the
  market as missing, and a host can offer the recording for review with its new
  `details::display`.
- `Evidence::path` is empty unless `RegionPolicy::Unlisted` accepted a
  recording. That policy still works as before with `details::get` and
  `Sources::read`, except that it no longer accepts a recording with an
  unusable listing; do not combine it with `details::display`.
- Listing entries without a region or a well-formed ASIN are skipped. Before, a
  blank value could make the whole record a `Conflict`.

## [0.2.0] - 2026-12-22

Built against audible-rs rev `baf3ef9` (0.1.0-alpha.13), whose provider
interface replaces the one 0.1.0 used. Hosts on `797911b` stay on 0.1.0.

### Changed

- **Breaking:** implements `Provider::lookup` instead of `Provider::fetch`.
  `AUDIBLE_RS_REV` and the documented `rev` are now the full commit SHA.
- The AudioSilo work and recording ids, the regional ASINs and the listed
  regions are in `Record::evidence`; `Record::revision` is `None`.
- audible-rs now judges the marketplace from that evidence. The adapter
  returns a recording that is not listed for the requested region with what
  AudioSilo states, instead of `Mismatch`. `details::get` and `Sources::read`
  still report `Mismatch`.
- Several recordings that list the same regional ASIN are all returned.
- Episodes are `Unsupported` (was `Mismatch`), and `429` is `RateLimited`
  (was `Unavailable`).
- `Fields::spoken` uses only the recording's language, no longer the work's
  as a fallback.
- Every ISBN is mapped, not only a single one.
- Parts that ask for the same ASIN share one lookup.
- Hosts, tests and the example need only `audible-application` and
  `audible-domain`, no longer the `audible-rs` facade.

### Added

- `capabilities()`, for `Binding::public`.
- Field mapping: `first_published`, `abridged` and
  `Series::alternative_order`.
- audible-rs's provider contract suite runs against the adapter.

## [0.1.0] - 2026-12-19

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
