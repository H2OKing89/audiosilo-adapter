//! Which recording answers a key, and how AudioSilo's fields become
//! audible-rs `Fields`.
use crate::{RegionPolicy, SELECTION_ID};
use audible_application::library::details::{Fields, Issue, Record};
use audible_domain::library::metadata::{
    evidence::{Evidence, Link, Origin, Regions},
    fields::{
        Contributor, Date, Description, DurationValue, Image, ImageRef, Language, Precision,
        Series, TextFormat, Unit,
    },
    identity::{Id, Isbn, Medium, Scope, Subject, valid_text},
};
use serde_json::Value;
use std::{collections::BTreeSet, sync::Arc};

/// The namespace of regional ASINs, as `details::product::id` spells it.
pub(crate) const AUDIBLE: &str = "audible";
pub(crate) const ASIN: &str = "asin";

/// The most recordings returned for one ASIN. Each repeats the work's
/// fields, so a small document could otherwise expand without bound.
/// AudioSilo's own data never lists a regional ASIN on more than one.
const MAX_CANDIDATES: usize = 8;

/// Audible ASINs are 10 uppercase ASCII letters or digits. AudioSilo's
/// lookup is case-sensitive, so any other key would only produce a false
/// "not found"; it is rejected without a request.
pub(crate) fn plausible_asin(asin: &str) -> bool {
    asin.len() == 10
        && asin
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
}

/// A work id that is safe to put into a URL path.
pub(crate) fn plausible_slug(id: &str) -> bool {
    !id.is_empty()
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// The work id and recording id of a lookup answer.
pub(crate) fn hit(hit: &Value) -> Result<(&str, &str), Issue> {
    let work = hit
        .pointer("/work/id")
        .and_then(Value::as_str)
        .filter(|id| plausible_slug(id))
        .ok_or(Issue::Malformed)?;
    let recording = hit
        .get("recording_id")
        .and_then(Value::as_str)
        .ok_or(Issue::Malformed)?;
    // Empty only when a print ISBN matched a work without recordings.
    if recording.is_empty() {
        return Err(Issue::Mismatch);
    }
    Ok((work, recording))
}

/// A work document and the recording that lookup named in it.
pub(crate) struct Found {
    pub(crate) work: Arc<Value>,
    pub(crate) recording_id: String,
}

impl Found {
    /// The recordings that answer the regional ASIN `wanted`: every one that
    /// lists it for the region, or else the one lookup named. Each carries
    /// what AudioSilo states about it, so audible-rs can judge the match. Only
    /// the link that [`RegionPolicy::Unlisted`] adds copies the request.
    pub(crate) fn records(
        &self,
        wanted: &Id,
        policy: RegionPolicy,
        descriptions: bool,
    ) -> Result<Vec<Record>, Issue> {
        let Scope::Region(region) = &wanted.scope else {
            return Err(Issue::Unsupported);
        };
        let asin = wanted.value.as_str();
        let recordings: &[Value] = match self.work.get("recordings") {
            // The work has no recording yet.
            Some(Value::Null) => &[],
            Some(Value::Array(recordings)) => recordings,
            // Missing, or neither an array nor null.
            _ => return Err(Issue::Malformed),
        };
        let is_named =
            |r: &&Value| r.get("id").and_then(Value::as_str) == Some(self.recording_id.as_str());
        let mut same_id = recordings.iter().filter(is_named);
        // Lookup and the work must agree on the recording and its ASIN.
        let named = same_id.next().ok_or(Issue::Mismatch)?;
        if same_id.next().is_some() {
            return Err(Issue::Duplicate);
        }
        if !listings(named).any(|(a, _)| a == asin) {
            return Err(Issue::Mismatch);
        }
        let listed: Vec<&Value> = recordings
            .iter()
            .filter(|r| listings(r).any(|(a, g)| a == asin && g == region))
            .collect();
        if listed.is_empty() {
            let trusted = policy == RegionPolicy::Unlisted
                && all_listings_usable(named)
                && !listings(named).any(|(_, g)| g == region);
            return Ok(vec![self.record(named, wanted, trusted, descriptions)]);
        }
        if !listed.iter().any(is_named) {
            return Err(Issue::Mismatch);
        }
        if listed.len() > MAX_CANDIDATES {
            return Err(Issue::Duplicate);
        }
        Ok(listed
            .into_iter()
            .map(|r| self.record(r, wanted, false, descriptions))
            .collect())
    }

    /// `trusted` applies [`RegionPolicy::Unlisted`]: it links the wanted
    /// product to this recording although no listing does.
    fn record(&self, recording: &Value, wanted: &Id, trusted: bool, descriptions: bool) -> Record {
        let work = self.work.get("id").and_then(Value::as_str).unwrap_or("");
        let id = recording.get("id").and_then(Value::as_str).unwrap_or("");
        // A recording id is unique only within its work.
        let this = own("recording", Subject::Recording, format!("{work}/{id}"));
        let mut ids = vec![this.clone(), own("work", Subject::Work, work.to_owned())];
        // Thousands of recordings list several ASINs for one region; all of
        // them identify the recording.
        let listed: BTreeSet<(&str, &str)> = listings(recording).map(|(a, r)| (r, a)).collect();
        ids.extend(listed.iter().map(|(region, asin)| Id {
            issuer: AUDIBLE.into(),
            scheme: ASIN.into(),
            subject: Subject::Product,
            value: (*asin).to_owned(),
            scope: Scope::Region((*region).to_owned()),
            parent: None,
        }));
        let regions: BTreeSet<&str> = listed.iter().map(|(region, _)| *region).collect();
        // AudioSilo's lookup knows no regions, so only the policy may link a
        // regional product.
        let path = trusted.then(|| Link {
            from: wanted.clone(),
            to: this,
        });
        Record {
            fields: fields(&self.work, recording, descriptions),
            evidence: Evidence {
                origin: Origin::Provider,
                ids,
                subject: Subject::Recording,
                path: path.into_iter().collect(),
                regions: Regions::Listings {
                    included: regions.into_iter().map(str::to_owned).collect(),
                    excluded: Vec::new(),
                    // The API returns every listing AudioSilo has, unless an
                    // entry was unusable. That does not deny gaps in its
                    // data. audible-rs takes a link to a region that a
                    // complete list lacks for an exclusion, so the list is
                    // not called complete where the policy adds one.
                    exhaustive: !trusted && all_listings_usable(recording),
                },
            },
            // AudioSilo states no version of a record.
            revision: None,
            relevance: None,
        }
    }
}

/// An identifier AudioSilo assigns.
fn own(scheme: &str, subject: Subject, value: String) -> Id {
    Id {
        issuer: SELECTION_ID.into(),
        scheme: scheme.into(),
        subject,
        value,
        scope: Scope::Global,
        parent: None,
    }
}

/// The `id` of a person or series; an empty one identifies nothing.
fn ids(v: &Value, scheme: &str, subject: Subject) -> Vec<Id> {
    text(v, "id")
        .map(|id| own(scheme, subject, id))
        .filter(Id::valid)
        .into_iter()
        .collect()
}

/// The usable `(asin, region)` pairs a recording lists. One unusable id would
/// make audible-rs reject the whole record.
fn listings(recording: &Value) -> impl Iterator<Item = (&str, &str)> {
    recording
        .get("asin")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|entry| Some((entry.get("asin")?.as_str()?, entry.get("region")?.as_str()?)))
        .filter(|(asin, region)| plausible_asin(asin) && valid_text(region))
}

/// Whether [`listings`] returns every entry. One left out may name any region.
fn all_listings_usable(recording: &Value) -> bool {
    let entries = recording.get("asin").and_then(Value::as_array);
    entries.is_some_and(|all| all.len() == listings(recording).count())
}

/// A stated string, kept even when empty: `None` means unstated.
fn text(v: &Value, key: &str) -> Option<String> {
    v.get(key)?.as_str().map(str::to_owned)
}

/// Every credit in AudioSilo's order, including one without a name.
fn people(v: &Value, key: &str) -> Option<Vec<Contributor>> {
    Some(
        v.get(key)?
            .as_array()?
            .iter()
            .map(|person| Contributor {
                name: text(person, "name"),
                ids: ids(person, "person", Subject::Contributor),
                // The work document does not state roles.
                roles: None,
            })
            .collect(),
    )
}

fn position(v: &Value) -> Option<String> {
    match v.get("position")? {
        Value::String(text) => Some(text.clone()),
        // AudioSilo states positions as strings; accept a number defensively.
        Value::Number(number) => Some(number.to_string()),
        _ => None,
    }
}

/// An `https` URL with a host and without credentials, as AudioSilo's own
/// schema requires.
///
/// The URL is returned as the parser serialised it, not as AudioSilo spelled
/// it: the parser trims surrounding whitespace and drops tabs and newlines,
/// so the raw text could mean another host to a less forgiving parser than
/// the one that checked it. Userinfo is rejected because
/// `https://good.example@evil.example/` names the host after the `@`.
fn cover(recording: &Value) -> Option<String> {
    let url = reqwest::Url::parse(recording.get("cover_url")?.as_str()?).ok()?;
    (url.scheme() == "https"
        && url.host_str().is_some_and(|host| !host.is_empty())
        && url.username().is_empty()
        && url.password().is_none())
    .then(|| url.into())
}

/// Every ISBN of the recording, as AudioSilo spells it. The API leaves out
/// the marketplace of an ISBN even when AudioSilo knows it.
fn isbns(recording: &Value) -> Option<Vec<Isbn>> {
    Some(
        recording
            .get("isbn")?
            .as_array()?
            .iter()
            .filter_map(Value::as_str)
            .map(|isbn| Isbn {
                original: isbn.to_owned(),
                medium: Medium::Audio,
                subject: Subject::Edition,
                scope: Scope::Unknown,
            })
            .collect(),
    )
}

/// `abridgement` states both cases; the older `abridged` appears only when
/// true. Anything else is unknown.
fn abridged(recording: &Value) -> Option<bool> {
    match recording.get("abridgement").and_then(Value::as_str) {
        Some("abridged") => Some(true),
        Some("unabridged") => Some(false),
        _ => recording
            .get("abridged")
            .and_then(Value::as_bool)
            .filter(|abridged| *abridged),
    }
}

fn language(tag: String) -> Language {
    Language {
        original: tag.clone(),
        // AudioSilo states languages as BCP 47 tags.
        tag: Some(tag).filter(|tag| !tag.is_empty()),
    }
}

fn fields(work: &Value, recording: &Value, descriptions: bool) -> Fields {
    let series = work.get("series").and_then(Value::as_array).map(|all| {
        // AudioSilo lists primary series before variant reading orders.
        all.iter()
            .map(|s| Series {
                ids: ids(s, "series", Subject::Series),
                name: text(s, "name"),
                position: position(s),
                sort: None,
                // Also left out by older AudioSilo data, so its absence
                // does not prove a primary series.
                alternative_order: s.get("ordering_of").map(|_| true),
            })
            .collect()
    });
    Fields {
        title: text(work, "title"),
        subtitle: text(work, "subtitle"),
        description: descriptions
            .then(|| text(work, "description"))
            .flatten()
            .map(|text| Description {
                text,
                format: TextFormat::Unknown,
                language: None,
            }),
        spoken: text(recording, "language").map(|tag| vec![language(tag)]),
        runtime: recording
            .get("runtime_min")
            .and_then(Value::as_i64)
            .map(|minutes| DurationValue {
                original: minutes.to_string(),
                unit: Unit::Minutes,
                precision: Precision::Unknown,
            }),
        publisher: text(recording, "publisher"),
        release_date: text(recording, "release_date").map(Date::from),
        first_published: text(work, "first_published").map(Date::from),
        abridged: abridged(recording),
        isbns: isbns(recording),
        authors: people(work, "authors"),
        narrators: people(recording, "narrators"),
        series,
        images: cover(recording).map(|url| {
            vec![Image {
                kind: "cover".into(),
                reference: ImageRef::Url(url),
                origin: SELECTION_ID.into(),
                width: None,
                height: None,
                // `Fields::display` shows only labelled images.
                label: Some("cover".into()),
            }]
        }),
        ..Fields::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn asins() {
        assert!(plausible_asin("B0CJWTXLPJ"));
        assert!(plausible_asin("383715565X"));
        for bad in [
            "b0cjwtxlpj",
            "B0CJWTXLP",
            "B0CJWTXLPJX",
            "B0CJWTXLP-",
            "B0CJWTXLPÄ",
        ] {
            assert!(!plausible_asin(bad), "{bad}");
        }
    }

    #[test]
    fn slugs() {
        assert!(plausible_slug("der-astronaut"));
        assert!(plausible_slug("a_B-1"));
        for bad in ["", ".", "..", "a/b", "a.b", "a%2f", "a b", "ä"] {
            assert!(!plausible_slug(bad), "{bad}");
        }
    }

    #[test]
    fn covers() {
        let cover_of = |url: &str| cover(&serde_json::json!({ "cover_url": url }));
        let https = "https://m.media-amazon.com/images/I/91ae0OAgZtL.jpg";
        assert_eq!(cover_of(https).as_deref(), Some(https));
        for bad in [
            "javascript:alert(1)",
            "http://example.com/a.jpg",
            "file:///a",
            "",
            "/a.jpg",
            "https://user@example.com/a.jpg",
            "https://user:pw@example.com/a.jpg",
            // The newline is dropped by the parser, leaving userinfo.
            "https://good.example\n@evil.example/x.jpg",
        ] {
            assert_eq!(cover_of(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn covers_are_returned_as_validated() {
        let cover_of = |url: &str| cover(&serde_json::json!({ "cover_url": url }));
        // The checked, serialised URL is returned, never the raw text.
        assert_eq!(
            cover_of(" https://exa\tmple.com/x\n.jpg ").as_deref(),
            Some("https://example.com/x.jpg")
        );
        assert_eq!(
            cover_of("https://EXAMPLE.com/a b.jpg").as_deref(),
            Some("https://example.com/a%20b.jpg")
        );
    }
}
