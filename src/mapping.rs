//! Which recording answers a key, and how AudioSilo's fields become
//! audible-rs `Fields`.
use crate::RegionPolicy;
use audible_application::library::details::{Fields, Issue, Record};
use audible_domain::library::{
    Runtime,
    metadata::{Contributor, Series},
};
use serde_json::Value;
use std::collections::BTreeMap;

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
pub(crate) struct Found<'a> {
    pub(crate) work: &'a Value,
    pub(crate) recording_id: &'a str,
}

impl Found<'_> {
    /// The row for `asin` in the marketplace `region`.
    pub(crate) fn record(
        &self,
        asin: &str,
        region: &str,
        policy: RegionPolicy,
        descriptions: bool,
    ) -> Result<Record, Issue> {
        let recording = self.recording(asin, region, policy)?;
        let work_id = self.work.get("id").and_then(Value::as_str).unwrap_or("");
        Ok(Record {
            fields: fields(self.work, recording, descriptions),
            revision: Some(format!("audiosilo:{work_id}/{}", self.recording_id).into_bytes()),
        })
    }

    fn recording(&self, asin: &str, region: &str, policy: RegionPolicy) -> Result<&Value, Issue> {
        let recordings: &[Value] = match self.work.get("recordings") {
            // The work has no recording yet.
            Some(Value::Null) => &[],
            Some(Value::Array(recordings)) => recordings,
            // Missing, or neither an array nor null.
            _ => return Err(Issue::Malformed),
        };
        let named = |r: &&Value| r.get("id").and_then(Value::as_str) == Some(self.recording_id);
        let listed: Vec<&Value> = recordings
            .iter()
            .filter(|r| listings(r).any(|(a, g)| a == asin && g == region))
            .collect();
        if listed.len() > 1 || recordings.iter().filter(named).count() > 1 {
            return Err(Issue::Duplicate);
        }
        if let [recording] = listed[..] {
            // Lookup and the region listing must agree on the recording.
            return Some(recording).filter(named).ok_or(Issue::Mismatch);
        }
        if policy == RegionPolicy::Unlisted {
            let recording = recordings.iter().find(named).ok_or(Issue::Mismatch)?;
            if listings(recording).any(|(a, _)| a == asin)
                && !listings(recording).any(|(_, g)| g == region)
            {
                return Ok(recording);
            }
        }
        Err(Issue::Mismatch)
    }
}

/// The `(asin, region)` pairs a recording lists.
fn listings(recording: &Value) -> impl Iterator<Item = (&str, &str)> {
    recording
        .get("asin")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|entry| Some((entry.get("asin")?.as_str()?, entry.get("region")?.as_str()?)))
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
                id: text(person, "id"),
                role: None,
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

fn isbn(recording: &Value) -> Option<String> {
    match recording.get("isbn")?.as_array()?.as_slice() {
        [Value::String(isbn)] => Some(isbn.clone()),
        _ => None,
    }
}

fn fields(work: &Value, recording: &Value, descriptions: bool) -> Fields {
    let series = work.get("series").and_then(Value::as_array).map(|all| {
        // AudioSilo lists primary series before variant reading orders.
        all.iter()
            .map(|s| Series {
                id: text(s, "id"),
                name: text(s, "name"),
                position: position(s),
                sort: None,
            })
            .collect()
    });
    Fields {
        title: text(work, "title"),
        subtitle: text(work, "subtitle"),
        description: descriptions.then(|| text(work, "description")).flatten(),
        language: text(recording, "language").or_else(|| text(work, "language")),
        runtime: recording
            .get("runtime_min")
            .and_then(Value::as_i64)
            .map(Runtime::Minutes),
        publisher: text(recording, "publisher"),
        release_date: text(recording, "release_date"),
        isbn: isbn(recording),
        authors: people(work, "authors"),
        narrators: people(recording, "narrators"),
        series,
        images: cover(recording).map(|url| BTreeMap::from([("cover".to_owned(), url)])),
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
