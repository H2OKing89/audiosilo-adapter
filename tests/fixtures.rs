//! Offline tests: the adapter against a local fixture server.
mod host;

use audible_application::{
    account::identity::Profiled,
    deadline::Deadline,
    library::details::{
        Issue, Key, Record, Report, contract,
        display::{Mode, Selection as Shown},
        flow::{Binding, Findings, Input, Part, Use},
        get,
        policy::Grant,
        product,
        sources::{Selection, Sources},
    },
};
use audible_domain::{
    library::metadata::{
        comparison::{Feature, Reason},
        evidence::{Origin, Regional, Regions, Relation, Target},
        fields::{Date, ImageRef, Precision, Unit},
        identity::{Id, Identifier, Isbn, Medium, Scope, Subject},
    },
    marketplace::{LOCALES, require},
};
use audiosilo_adapter::{
    AudioSilo, Builder, DEFAULT_ORIGIN, RegionPolicy, SELECTION_ID, capabilities,
};
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Write},
    net::{TcpListener, TcpStream},
    sync::{Arc, Mutex, OnceLock},
    time::{Duration, Instant},
};

const ASIN: &str = "B012345678";
const LIMIT: usize = 2 * 1024 * 1024;

// ---------------------------------------------------------------- server

#[derive(Clone)]
struct Reply {
    status: u16,
    content_type: Option<&'static str>,
    headers: Vec<(&'static str, String)>,
    body: Vec<u8>,
    /// Send `Content-Length`; otherwise the body ends when the connection closes.
    length: bool,
    /// Wait this long before answering; [`Reply::stalled`] never answers
    /// within a test.
    delay: Duration,
}

impl Reply {
    fn json(status: u16, body: impl ToString) -> Self {
        Self {
            status,
            content_type: Some("application/json; charset=utf-8"),
            headers: Vec::new(),
            body: body.to_string().into_bytes(),
            length: true,
            delay: Duration::ZERO,
        }
    }
    fn ok(body: impl ToString) -> Self {
        Self::json(200, body)
    }
    fn error(status: u16) -> Self {
        Self::json(status, json!({"error": "fixture error"}))
    }
    fn html(status: u16) -> Self {
        Self {
            content_type: Some("text/html; charset=utf-8"),
            body: b"<!doctype html><title>Not Found</title>".to_vec(),
            ..Self::json(status, "")
        }
    }
    fn header(mut self, name: &'static str, value: &str) -> Self {
        self.headers.push((name, value.into()));
        self
    }
    fn after(mut self, delay: Duration) -> Self {
        self.delay = delay;
        self
    }
    fn stalled() -> Self {
        Self::error(200).after(Duration::from_secs(60))
    }
}

struct Request {
    target: String,
    user_agent: Option<String>,
}

/// Answers each connection by its request target, so concurrent requests
/// and their order do not matter.
struct Server {
    origin: String,
    seen: Arc<Mutex<Vec<Request>>>,
}

impl Server {
    fn start(route: impl Fn(&str) -> Reply + Send + Sync + 'static) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let origin = format!("http://{}/", listener.local_addr().unwrap());
        let seen = Arc::new(Mutex::new(Vec::new()));
        let route = Arc::new(route);
        let log = seen.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(stream) = stream else { continue };
                let (route, log) = (route.clone(), log.clone());
                std::thread::spawn(move || answer(stream, &*route, &log));
            }
        });
        Self { origin, seen }
    }

    /// Every route answers with the same reply.
    fn always(reply: Reply) -> Self {
        Self::start(move |_| reply.clone())
    }

    fn builder(&self) -> Builder {
        AudioSilo::builder().origin(self.origin.clone())
    }

    fn provider(&self) -> AudioSilo {
        self.builder().build().unwrap()
    }

    fn targets(&self) -> Vec<String> {
        let seen = self.seen.lock().unwrap();
        seen.iter().map(|r| r.target.clone()).collect()
    }

    fn count(&self, prefix: &str) -> usize {
        self.targets()
            .iter()
            .filter(|t| t.starts_with(prefix))
            .count()
    }
}

fn answer(stream: TcpStream, route: &(dyn Fn(&str) -> Reply + Sync), log: &Mutex<Vec<Request>>) {
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    if reader.read_line(&mut line).is_err() {
        return;
    }
    let target = line
        .split_whitespace()
        .nth(1)
        .unwrap_or_default()
        .to_owned();
    let mut user_agent = None;
    loop {
        let mut header = String::new();
        if reader.read_line(&mut header).unwrap_or(0) == 0 || header.trim().is_empty() {
            break;
        }
        if let Some((name, value)) = header.split_once(':')
            && name.eq_ignore_ascii_case("user-agent")
        {
            user_agent = Some(value.trim().to_owned());
        }
    }
    let reply = route(&target);
    log.lock().unwrap().push(Request { target, user_agent });
    let mut stream = reader.into_inner();
    std::thread::sleep(reply.delay);
    let mut head = format!("HTTP/1.1 {} Fixture\r\nConnection: close\r\n", reply.status);
    if let Some(content_type) = reply.content_type {
        head += &format!("Content-Type: {content_type}\r\n");
    }
    for (name, value) in &reply.headers {
        head += &format!("{name}: {value}\r\n");
    }
    if reply.length {
        head += &format!("Content-Length: {}\r\n", reply.body.len());
    }
    head += "\r\n";
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(&reply.body);
}

// --------------------------------------------------------------- catalogue

fn recording(id: &str, listings: &[(&str, &str)]) -> Value {
    let asins: Vec<Value> = listings
        .iter()
        .map(|(region, asin)| json!({"region": region, "asin": asin}))
        .collect();
    json!({
        "id": id,
        "narrators": [{"id": "reader", "name": "Reader"}],
        "language": "en",
        "runtime_min": 437,
        "release_date": "2023-09",
        "abridgement": "unabridged",
        "publisher": "Publisher of Record",
        "asin": asins,
        "isbn": ["9798888439524"],
        "cover_url": "https://m.media-amazon.com/images/I/91ae0OAgZtL.jpg",
        "chapter_count": 16
    })
}

fn work(id: &str, recordings: Value) -> Value {
    json!({
        "id": id,
        "title": "Test",
        "subtitle": "",
        "description": "Community-written text.",
        "language": "de",
        "first_published": "2021",
        "genres": ["fantasy"],
        "authors": [
            {"id": "writer", "name": "Writer"},
            {"id": "nameless"},
            {"id": "blank", "name": ""}
        ],
        "series": [
            {"id": "main", "name": "Main", "position": "2.5"},
            {"id": "numbered", "name": "Numbered", "position": 3},
            {"id": "alt", "name": "Alternative order", "position": "1", "ordering_of": "main"}
        ],
        "recordings": recordings
    })
}

fn isbn(original: &str) -> Isbn {
    Isbn {
        original: original.into(),
        medium: Medium::Audio,
        subject: Subject::Edition,
        scope: Scope::Unknown,
    }
}

fn hit(work: &str, recording: &str) -> Reply {
    Reply::ok(json!({"work": {"id": work, "title": "Test"}, "recording_id": recording}))
}

fn lookup(asin: &str) -> String {
    format!("/api/v1/lookup?asin={asin}")
}

/// Lookup names `book`/`rec`; the work document is `doc`.
fn catalogue(doc: Value) -> Server {
    Server::start(move |target| match target {
        t if t == lookup(ASIN) => hit("book", "rec"),
        "/api/v1/works/book" => Reply::ok(&doc),
        _ => Reply::error(404),
    })
}

fn standard() -> Value {
    work(
        "book",
        json!([recording("rec", &[("us", ASIN), ("uk", "B0UK000000")])]),
    )
}

// ----------------------------------------------------------------- driving

fn clock() -> Duration {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed()
}

fn within(budget: Duration) -> Deadline {
    Deadline::new(clock() + budget, clock)
}

fn titles(asins: &[&str]) -> Vec<Key> {
    asins
        .iter()
        .map(|asin| Key::Title((*asin).into()))
        .collect()
}

fn bind(source: &AudioSilo) -> Binding<'static> {
    let provider = Arc::new(source.clone());
    Binding::public(SELECTION_ID, capabilities(), Some(provider), None)
}

async fn read_keys(source: &AudioSilo, market: &str, keys: &[Key]) -> Report {
    get(
        &bind(source),
        "reader",
        require(market).unwrap(),
        keys,
        within(Duration::from_secs(20)),
    )
    .await
    .unwrap()
}

/// A request for one identifier without a library target.
fn input(key: Identifier) -> Input {
    let mut grant = Grant::new("reader", "test", SELECTION_ID);
    grant.keys.push(key.clone());
    Input {
        grant,
        explicit: Some(key),
    }
}

fn asin(market: &str, asin: &str) -> Id {
    product::id(require(market).unwrap(), &Key::Title(asin.into()))
}

fn own(scheme: &str, subject: Subject, value: &str) -> Id {
    Id {
        issuer: "audiosilo".into(),
        scheme: scheme.into(),
        subject,
        value: value.into(),
        scope: Scope::Global,
        parent: None,
    }
}

fn recording_id(value: &str) -> Id {
    own("recording", Subject::Recording, value)
}

/// Everything the application found out about each requested id.
async fn findings(source: &AudioSilo, wanted: &[Id]) -> Vec<Result<Findings, Issue>> {
    let inputs: Vec<Input> = wanted
        .iter()
        .map(|id| input(Identifier::Assigned(id.clone())))
        .collect();
    let deadline = within(Duration::from_secs(20));
    let report = bind(source)
        .read("reader", &inputs, deadline)
        .await
        .unwrap();
    let part = |part| match part {
        Part::Answered(found) => Ok(*found),
        Part::Failed(issue) => Err(issue),
        Part::Choose(keys) => panic!("{keys:?}"),
    };
    report.entries.into_iter().map(part).collect()
}

async fn read(source: &AudioSilo, market: &str, asins: &[&str]) -> Report {
    read_keys(source, market, &titles(asins)).await
}

async fn one(source: &AudioSilo, market: &str) -> Result<Record, Issue> {
    let report = read(source, market, &[ASIN]).await;
    assert_eq!(report.interrupted, None);
    report.entries[0].result.clone()
}

fn results(report: &Report) -> Vec<Result<(), Issue>> {
    report
        .entries
        .iter()
        .map(|e| e.result.as_ref().map(|_| ()).map_err(|i| *i))
        .collect()
}

// ------------------------------------------------------------------- tests

#[tokio::test]
async fn exact_match_maps_every_field() {
    let server = catalogue(standard());
    let report = read(&server.provider(), "us", &[ASIN]).await;
    assert!(report.complete(), "{report:?}");
    let entry = &report.entries[0];
    assert_eq!(entry.actual.as_ref(), Some(&entry.requested));
    let record = entry.result.as_ref().unwrap();
    assert_eq!(record.revision, None, "AudioSilo states no version");
    assert_eq!(record.evidence.origin, Origin::Provider);
    assert_eq!(record.evidence.subject, Subject::Recording);
    assert_eq!(
        record.evidence.ids,
        [
            recording_id("book/rec"),
            own("work", Subject::Work, "book"),
            asin("uk", "B0UK000000"),
            asin("us", ASIN),
        ]
    );
    assert_eq!(record.evidence.path, [], "the listing is the evidence");
    assert_eq!(
        record.evidence.regions,
        Regions::Listings {
            included: vec!["uk".into(), "us".into()],
            excluded: vec![],
            exhaustive: true,
        }
    );

    let fields = &record.fields;
    assert_eq!(fields.title.as_deref(), Some("Test"));
    assert_eq!(fields.subtitle.as_deref(), Some(""), "explicit empty kept");
    assert_eq!(
        fields.description.as_deref(),
        Some("Community-written text.")
    );
    let spoken = fields.spoken.as_ref().unwrap();
    assert_eq!(spoken.len(), 1, "the recording's language only");
    assert_eq!(spoken[0].original, "en");
    assert_eq!(spoken[0].tag.as_deref(), Some("en"));
    let runtime = fields.runtime.as_ref().unwrap();
    assert_eq!(runtime.original, "437");
    assert_eq!(runtime.unit, Unit::Minutes);
    assert_eq!(runtime.precision, Precision::Unknown);
    assert_eq!(fields.abridged, Some(false));
    assert_eq!(fields.first_published, Some(Date::Year(2021)));
    assert_eq!(fields.publisher.as_deref(), Some("Publisher of Record"));
    assert_eq!(fields.release_date, Some(Date::Month(2023, 9)));
    assert_eq!(fields.isbns, Some(vec![isbn("9798888439524")]));
    let cover = "https://m.media-amazon.com/images/I/91ae0OAgZtL.jpg";
    let images = fields.images.as_ref().unwrap();
    assert_eq!(images.len(), 1);
    assert_eq!(images[0].kind, "cover");
    assert_eq!(images[0].reference, ImageRef::Url(cover.into()));
    assert_eq!(fields.display().images["cover"], cover);
    assert_eq!(fields.categories, None, "genres are not categories");
    assert_eq!(fields.contributors, None);

    let authors = fields.authors.as_ref().unwrap();
    let names: Vec<_> = authors.iter().map(|a| a.name.as_deref()).collect();
    assert_eq!(names, [Some("Writer"), None, Some("")]);
    assert_eq!(
        authors[1].ids,
        [own("person", Subject::Contributor, "nameless")]
    );
    assert!(authors.iter().all(|a| a.roles.is_none()));
    let narrators = fields.narrators.as_ref().unwrap();
    assert_eq!(narrators[0].name.as_deref(), Some("Reader"));
    assert_eq!(
        narrators[0].ids,
        [own("person", Subject::Contributor, "reader")]
    );

    let series = fields.series.as_ref().unwrap();
    let positions: Vec<_> = series.iter().map(|s| s.position.as_deref()).collect();
    assert_eq!(positions, [Some("2.5"), Some("3"), Some("1")]);
    assert_eq!(series[2].ids, [own("series", Subject::Series, "alt")]);
    let alternative: Vec<_> = series.iter().map(|s| s.alternative_order).collect();
    assert_eq!(alternative, [None, None, Some(true)]);
    assert!(series.iter().all(|s| s.sort.is_none()));

    assert_eq!(
        server.targets(),
        [lookup(ASIN), "/api/v1/works/book".into()]
    );
}

#[tokio::test]
async fn default_user_agent_is_sent() {
    let server = catalogue(standard());
    one(&server.provider(), "us").await.unwrap();
    let seen = server.seen.lock().unwrap();
    let expected = concat!("audiosilo-adapter/", env!("CARGO_PKG_VERSION"));
    assert_eq!(seen.len(), 2);
    assert!(
        seen.iter()
            .all(|r| r.user_agent.as_deref() == Some(expected))
    );
}

#[tokio::test]
async fn custom_user_agent_is_sent() {
    let server = catalogue(standard());
    let source = server.builder().user_agent("host-app/2").build().unwrap();
    one(&source, "us").await.unwrap();
    let seen = server.seen.lock().unwrap();
    assert!(
        seen.iter()
            .all(|r| r.user_agent.as_deref() == Some("host-app/2"))
    );
}

#[tokio::test]
async fn questionable_values_are_left_out() {
    let mut rec = recording("rec", &[("us", ASIN)]);
    rec["isbn"] = json!(["9780000000001", "9780000000002"]);
    rec["cover_url"] = json!("javascript:alert(1)");
    rec["runtime_min"] = json!(437.5);
    rec["abridgement"] = json!("partly");
    rec.as_object_mut().unwrap().remove("language");
    let server = catalogue(work("book", json!([rec])));
    let fields = one(&server.provider(), "us").await.unwrap().fields;
    assert_eq!(
        fields.isbns,
        Some(vec![isbn("9780000000001"), isbn("9780000000002")]),
        "every ISBN"
    );
    assert_eq!(fields.abridged, None, "unknown abridgement");
    assert_eq!(fields.images, None, "javascript: cover");
    assert_eq!(fields.runtime, None, "fractional runtime");
    assert_eq!(fields.spoken, None, "the work's language is not spoken");

    let mut rec = recording("rec", &[("us", ASIN)]);
    rec["isbn"] = json!([]);
    rec.as_object_mut().unwrap().remove("abridgement");
    rec["abridged"] = json!(true);
    rec["cover_url"] = json!("http://m.media-amazon.com/images/I/x.jpg");
    let server = catalogue(work("book", json!([rec])));
    let fields = one(&server.provider(), "us").await.unwrap().fields;
    assert_eq!(fields.isbns, Some(vec![]), "explicitly no ISBN");
    assert_eq!(fields.abridged, Some(true), "the older flag");
    assert_eq!(fields.images, None, "plain http cover");

    // The checked URL is returned, not the raw text around it.
    let mut rec = recording("rec", &[("us", ASIN)]);
    rec["cover_url"] = json!(" https://exa\tmple.com/x\n.jpg ");
    let server = catalogue(work("book", json!([rec])));
    let fields = one(&server.provider(), "us").await.unwrap().fields;
    let images = fields.display().images;
    assert_eq!(images["cover"], "https://example.com/x.jpg");

    let mut rec = recording("rec", &[("us", ASIN)]);
    rec["cover_url"] = json!("https://good.example\n@evil.example/x.jpg");
    let server = catalogue(work("book", json!([rec])));
    let fields = one(&server.provider(), "us").await.unwrap().fields;
    assert_eq!(fields.images, None, "cover with userinfo");
}

#[tokio::test]
async fn descriptions_can_be_disabled() {
    let server = catalogue(standard());
    let source = server.builder().descriptions(false).build().unwrap();
    let fields = one(&source, "us").await.unwrap().fields;
    assert_eq!(fields.description, None);
    assert_eq!(fields.title.as_deref(), Some("Test"));
}

#[tokio::test]
async fn other_market_is_a_mismatch() {
    let server = catalogue(work("book", json!([recording("rec", &[("uk", ASIN)])])));
    let report = read(&server.provider(), "us", &[ASIN]).await;
    assert_eq!(report.entries[0].result, Err(Issue::Mismatch));
    assert_eq!(report.entries[0].actual, None);
    assert!(!report.complete());

    // A host that reads findings still sees what AudioSilo has.
    let found = findings(&server.provider(), &[asin("us", ASIN)]).await;
    let found = found[0].as_ref().unwrap();
    assert_eq!(found.candidates.len(), 1);
    assert_eq!(found.candidates[0].usage, Use::Blocked);
    assert_eq!(found.candidates[0].assessment.region, Regional::Unlisted);
    assert!(found.automatic().is_none());
}

/// AudioSilo has thousands of recordings with several ASINs in one region.
#[tokio::test]
async fn every_asin_of_a_region_is_reported() {
    let second = "B0SECOND00";
    let doc = work(
        "book",
        json!([recording(
            "rec",
            &[("us", ASIN), ("us", second), ("de", ASIN), ("de", second)]
        )]),
    );
    let server = Server::start(move |target| match target {
        "/api/v1/works/book" => Reply::ok(&doc),
        t if t.starts_with("/api/v1/lookup") => hit("book", "rec"),
        _ => Reply::error(404),
    });
    for market in ["us", "de"] {
        let report = read(&server.provider(), market, &[ASIN, second]).await;
        assert!(report.complete(), "{market}: {report:?}");
        for entry in &report.entries {
            assert_eq!(entry.actual.as_ref(), Some(&entry.requested));
        }
    }
    // A library product of another region is no contradiction either.
    let found = findings(&server.provider(), &[asin("us", ASIN)]).await;
    let record = &found[0].as_ref().unwrap().candidates[0].record;
    for listed in [("us", ASIN), ("us", second), ("de", ASIN), ("de", second)] {
        assert!(record.evidence.ids.contains(&asin(listed.0, listed.1)));
    }
    let target = Target {
        product: asin("de", second),
        recordings: vec![],
        edition_numbers: vec![],
    };
    let assessment = record.assess(None, Some(&target));
    assert_eq!(assessment.identity, Relation::Confirmed);
}

/// The region has two ASINs, and the requested one is neither.
#[tokio::test]
async fn another_asin_than_the_listed_ones_conflicts() {
    let listings = [("uk", ASIN), ("us", "B0SECOND00"), ("us", "B0THIRD000")];
    let server = catalogue(work("book", json!([recording("rec", &listings)])));
    let found = findings(&server.provider(), &[asin("us", ASIN)]).await;
    let found = found[0].as_ref().unwrap();
    assert_eq!(found.candidates[0].usage, Use::Conflict);
    assert_eq!(one(&server.provider(), "us").await, Err(Issue::Mismatch));
}

/// An unusable entry does not spoil the others, but it may name any region.
#[tokio::test]
async fn unusable_listings_are_skipped() {
    for entry in [
        json!({"region": "de"}),
        json!({"region": "us", "asin": ""}),
        json!({"region": "us", "asin": " B0"}),
        json!({"region": "", "asin": "B0SECOND00"}),
        json!(null),
    ] {
        let mut rec = recording("rec", &[("us", ASIN)]);
        rec["asin"].as_array_mut().unwrap().push(entry.clone());
        let server = catalogue(work("book", json!([rec])));
        let record = one(&server.provider(), "us").await.unwrap();
        assert_eq!(record.evidence.ids.len(), 3, "{entry}");
        assert_eq!(
            record.evidence.regions,
            Regions::Listings {
                included: vec!["us".into()],
                excluded: vec![],
                exhaustive: false,
            },
            "{entry}"
        );
        // It could be the listing that contradicts the request.
        let unlisted = server.builder().region_policy(RegionPolicy::Unlisted);
        let unlisted = unlisted.build().unwrap();
        assert_eq!(one(&unlisted, "de").await, Err(Issue::Mismatch), "{entry}");
    }
}

#[tokio::test]
async fn implausible_asins_are_invalid_without_a_request() {
    let server = catalogue(standard());
    let report = read(
        &server.provider(),
        "us",
        &["b012345678", "B01234567", "B0123456789"],
    )
    .await;
    assert_eq!(results(&report), vec![Err(Issue::Invalid); 3]);
    assert!(server.targets().is_empty());
}

#[tokio::test]
async fn episodes_are_not_supported() {
    let server = catalogue(standard());
    let keys = [Key::Episode {
        asin: ASIN.into(),
        parent: None,
    }];
    let report = read_keys(&server.provider(), "us", &keys).await;
    assert_eq!(report.entries[0].result, Err(Issue::Unsupported));

    // `Sources` declares its own capabilities, so the adapter is asked.
    let choice = Selection::Custom(SELECTION_ID.into());
    let mut sources = Sources::new("reader", require("us").unwrap()).unwrap();
    let provider = Profiled::new("reader", server.provider());
    sources.bind(choice.clone(), provider).unwrap();
    let deadline = within(Duration::from_secs(20));
    let snapshot = sources.read(choice, &keys, deadline).await.unwrap();
    assert_eq!(snapshot.report.interrupted, None);
    assert_eq!(snapshot.report.entries[0].result, Err(Issue::Unsupported));
    assert!(server.targets().is_empty());
}

#[tokio::test]
async fn sources_read_titles() {
    let server = catalogue(standard());
    let choice = Selection::Custom(SELECTION_ID.into());
    let mut sources = Sources::new("reader", require("us").unwrap()).unwrap();
    let provider = Profiled::new("reader", server.provider());
    sources.bind(choice.clone(), provider).unwrap();
    let deadline = within(Duration::from_secs(20));
    let snapshot = sources
        .read(choice, &titles(&[ASIN]), deadline)
        .await
        .unwrap();
    assert!(snapshot.report.complete(), "{snapshot:?}");
}

#[test]
fn capabilities_cover_regional_titles_only() {
    let accepts = |id: Id| (capabilities().accepts)(&Identifier::Assigned(id));
    let title = asin("us", ASIN);
    assert!(accepts(title.clone()));
    for other in [
        Id {
            issuer: "audiosilo".into(),
            ..title.clone()
        },
        Id {
            scheme: "sku".into(),
            ..title.clone()
        },
        Id {
            subject: Subject::Episode,
            ..title.clone()
        },
        Id {
            scope: Scope::Global,
            ..title.clone()
        },
        Id {
            scope: Scope::Region("gb".into()),
            ..title.clone()
        },
        Id {
            scope: Scope::Region("US".into()),
            ..title
        },
    ] {
        assert!(!accepts(other.clone()), "{other:?}");
    }
    assert!(!(capabilities().accepts)(&Identifier::Isbn(isbn(
        "9798888439524"
    ))));
}

#[tokio::test]
async fn passes_the_provider_contract() {
    let server = catalogue(standard());
    let binding = bind(&server.provider());
    let expected = one(&server.provider(), "us").await.unwrap();
    let key = Identifier::Assigned(asin("us", ASIN));
    contract::check_confirmed(&binding, "reader", input(key), &expected).await;
    contract::basic(&binding, require("us").unwrap(), Key::Title(ASIN.into())).await;
}

/// One call can ask for an ASIN twice and in several marketplaces.
#[tokio::test]
async fn parts_for_one_asin_share_a_lookup() {
    let server = catalogue(standard());
    let wanted = [asin("us", ASIN), asin("uk", ASIN), asin("us", ASIN)];
    let found = findings(&server.provider(), &wanted).await;
    let usage: Vec<Use> = found
        .iter()
        .map(|f| f.as_ref().unwrap().candidates[0].usage)
        .collect();
    // uk lists another ASIN for this recording.
    assert_eq!(usage, [Use::Confirmed, Use::Conflict, Use::Confirmed]);
    assert_eq!(server.targets().len(), 2);
}

#[tokio::test]
async fn json_404_from_lookup_is_missing() {
    let server = Server::always(Reply::json(404, json!({"error": "not found"})));
    let report = read(&server.provider(), "us", &[ASIN]).await;
    assert_eq!(report.entries[0].result, Err(Issue::Missing));
    assert!(report.complete());
    assert_eq!(server.targets(), [lookup(ASIN)]);
}

#[tokio::test]
async fn other_404s_are_unavailable() {
    let html = Server::always(Reply::html(404));
    assert_eq!(one(&html.provider(), "us").await, Err(Issue::Unavailable));
    let no_envelope = Server::always(Reply::json(404, json!({"message": "gone"})));
    assert_eq!(
        one(&no_envelope.provider(), "us").await,
        Err(Issue::Unavailable)
    );
}

#[tokio::test]
async fn unreadable_documents_are_malformed() {
    let asins = [
        "B000000001",
        "B000000002",
        "B000000003",
        "B000000004",
        "B000000005",
    ];
    // A valid lookup answer, only too large.
    let big = json!({"work": {"id": "book"}, "recording_id": "rec", "pad": "x".repeat(LIMIT)});
    let doc = standard();
    let server = Server::start(
        move |target| match target.strip_prefix("/api/v1/lookup?asin=") {
            Some("B000000001") => Reply::ok("not json"),
            Some("B000000002") => Reply::ok("[1, 2]"),
            Some("B000000003") => Reply {
                content_type: Some("text/html"),
                ..hit("book", "rec")
            },
            Some("B000000004") => Reply::ok(&big),
            Some("B000000005") => Reply {
                length: false,
                ..Reply::ok(&big)
            },
            _ if target == "/api/v1/works/book" => Reply::ok(&doc),
            _ => Reply::error(404),
        },
    );
    let report = read(&server.provider(), "us", &asins).await;
    assert_eq!(report.interrupted, None);
    assert_eq!(results(&report), vec![Err(Issue::Malformed); 5]);
}

#[tokio::test]
async fn single_failures_do_not_stop_the_batch() {
    let doc = standard();
    let server = Server::start(
        move |target| match target.strip_prefix("/api/v1/lookup?asin=") {
            Some("B000000500") => Reply::error(500),
            Some("B000000400") => Reply::error(400),
            Some(ASIN) => hit("book", "rec"),
            _ if target == "/api/v1/works/book" => Reply::ok(&doc),
            _ => Reply::error(404),
        },
    );
    let report = read(
        &server.provider(),
        "us",
        &["B000000500", "B000000400", ASIN],
    )
    .await;
    assert_eq!(report.interrupted, None);
    assert_eq!(
        results(&report),
        [Err(Issue::Unavailable), Err(Issue::Malformed), Ok(())]
    );
}

async fn batch_stops_on(status: u16, issue: Issue) {
    let server = Server::always(Reply::error(status).header("Retry-After", "1"));
    let asins: Vec<String> = (0..12).map(|n| format!("B{n:09}")).collect();
    let asins: Vec<&str> = asins.iter().map(String::as_str).collect();
    let report = read(&server.provider(), "us", &asins).await;
    assert_eq!(report.interrupted, Some(issue), "{status}");
    assert_eq!(results(&report), vec![Err(issue); 12]);
    assert!(!report.complete());
    // Only the lookups already in flight when the first answer arrived.
    let lookups = server.count("/api/v1/lookup");
    assert!((1..=4).contains(&lookups), "{status}: {lookups} lookups");
    assert_eq!(server.count("/api/v1/works/"), 0);
}

#[tokio::test]
async fn rate_limit_stops_the_batch() {
    batch_stops_on(429, Issue::RateLimited).await;
}

#[tokio::test]
async fn unavailable_service_stops_the_batch() {
    batch_stops_on(503, Issue::Unavailable).await;
}

#[tokio::test]
async fn connection_failure_stops_the_batch() {
    let closed = TcpListener::bind("127.0.0.1:0").unwrap();
    let origin = format!("http://{}", closed.local_addr().unwrap());
    drop(closed);
    let source = AudioSilo::builder().origin(origin).build().unwrap();
    let report = read(&source, "us", &[ASIN, "B000000002"]).await;
    assert_eq!(report.interrupted, Some(Issue::Unavailable));
}

#[tokio::test]
async fn rows_before_a_stop_are_kept() {
    let doc = standard();
    let server = Server::start(move |target| match target {
        t if t == lookup(ASIN) => hit("book", "rec"),
        "/api/v1/works/book" => Reply::ok(&doc),
        // Answered after the first key has been recorded.
        _ => Reply::error(429).after(Duration::from_millis(500)),
    });
    let report = read(&server.provider(), "us", &[ASIN, "B000000002"]).await;
    assert_eq!(report.interrupted, Some(Issue::RateLimited));
    assert!(report.entries[0].result.is_ok(), "{report:?}");
    assert_eq!(report.entries[1].result, Err(Issue::RateLimited));
}

#[tokio::test]
async fn work_404_after_lookup_is_unavailable() {
    let server = Server::start(|target| match target {
        t if t == lookup(ASIN) => hit("book", "rec"),
        "/api/v1/works/book" => Reply::json(404, json!({"error": "work not found"})),
        _ => Reply::error(500),
    });
    assert_eq!(one(&server.provider(), "us").await, Err(Issue::Unavailable));
}

#[tokio::test]
async fn retired_slug_is_followed_once_by_its_body() {
    let doc = standard();
    let server = Server::start(move |target| match target {
        t if t == lookup(ASIN) => hit("old", "rec"),
        "/api/v1/works/old" => Reply::json(301, json!({"redirect": "book"}))
            .header("Location", "/api/v1/works/elsewhere"),
        "/api/v1/works/book" => Reply::ok(&doc),
        _ => Reply::error(500),
    });
    let record = one(&server.provider(), "us").await.unwrap();
    assert_eq!(record.fields.title.as_deref(), Some("Test"));
    assert_eq!(record.evidence.ids[0], recording_id("book/rec"));
    assert_eq!(
        server.targets(),
        [
            lookup(ASIN),
            "/api/v1/works/old".into(),
            "/api/v1/works/book".into()
        ]
    );
}

#[tokio::test]
async fn unusable_redirects_are_rejected() {
    let invalid = Server::start(|target| match target {
        t if t == lookup(ASIN) => hit("old", "rec"),
        "/api/v1/works/old" => Reply::json(301, json!({"redirect": "../lookup"})),
        _ => Reply::error(500),
    });
    assert_eq!(one(&invalid.provider(), "us").await, Err(Issue::Malformed));
    assert_eq!(invalid.count("/api/v1/works/"), 1);

    let twice = Server::start(|target| match target {
        t if t == lookup(ASIN) => hit("old", "rec"),
        "/api/v1/works/old" => Reply::json(301, json!({"redirect": "older"})),
        "/api/v1/works/older" => Reply::json(301, json!({"redirect": "oldest"})),
        _ => Reply::error(500),
    });
    assert_eq!(one(&twice.provider(), "us").await, Err(Issue::Unavailable));
    assert_eq!(twice.count("/api/v1/works/"), 2);
}

#[tokio::test]
async fn work_must_be_the_one_fetched() {
    let server = catalogue(work("other", json!([recording("rec", &[("us", ASIN)])])));
    assert_eq!(one(&server.provider(), "us").await, Err(Issue::Mismatch));
}

#[tokio::test]
async fn null_recordings_are_a_mismatch() {
    let server = catalogue(work("book", Value::Null));
    assert_eq!(one(&server.provider(), "us").await, Err(Issue::Mismatch));
    let server = catalogue(work("book", json!("rec")));
    assert_eq!(one(&server.provider(), "us").await, Err(Issue::Malformed));
}

#[tokio::test]
async fn missing_recordings_are_malformed() {
    let mut doc = work("book", json!([]));
    doc.as_object_mut().unwrap().remove("recordings");
    let server = catalogue(doc);
    assert_eq!(one(&server.provider(), "us").await, Err(Issue::Malformed));
}

#[tokio::test]
async fn region_match_on_another_recording_is_a_mismatch() {
    let server = catalogue(work(
        "book",
        json!([
            recording("rec", &[("uk", ASIN)]),
            recording("rec2", &[("us", ASIN)])
        ]),
    ));
    assert_eq!(one(&server.provider(), "us").await, Err(Issue::Mismatch));
}

#[tokio::test]
async fn ambiguous_recordings_are_duplicates() {
    let two_listed = catalogue(work(
        "book",
        json!([
            recording("rec", &[("us", ASIN)]),
            recording("rec2", &[("us", ASIN)])
        ]),
    ));
    assert_eq!(
        one(&two_listed.provider(), "us").await,
        Err(Issue::Duplicate)
    );
    // Both are reported, and neither is chosen for the host.
    let found = findings(&two_listed.provider(), &[asin("us", ASIN)]).await;
    let found = found[0].as_ref().unwrap();
    assert_eq!(found.candidates.len(), 2);
    assert!(found.automatic().is_none());
    // A document cannot expand into any number of records.
    let mut many = vec![recording("rec", &[("us", ASIN)])];
    many.extend((0..8).map(|n| recording(&format!("rec{n}"), &[("us", ASIN)])));
    let many = catalogue(work("book", json!(many)));
    let found = findings(&many.provider(), &[asin("us", ASIN)]).await;
    assert_eq!(found, [Err(Issue::Duplicate)]);
    let repeated_id = catalogue(work(
        "book",
        json!([recording("rec", &[("us", ASIN)]), recording("rec", &[])]),
    ));
    assert_eq!(
        one(&repeated_id.provider(), "us").await,
        Err(Issue::Duplicate)
    );
}

/// The live shape of works/der-astronaut: both German recordings are listed
/// only under uk and us.
fn astronaut(extra: &[(&str, &str)]) -> Server {
    let mut listings = vec![("uk", "3837155668"), ("us", "3837155668")];
    listings.extend_from_slice(extra);
    let mut doc = work(
        "der-astronaut",
        json!([
            recording("richard-barenberg-2021", &listings),
            recording(
                "richard-barenberg-2021-2",
                &[("uk", "383715565X"), ("us", "383715565X")]
            )
        ]),
    );
    doc["title"] = json!("Der Astronaut");
    Server::start(move |target| match target {
        "/api/v1/lookup?asin=3837155668" => hit("der-astronaut", "richard-barenberg-2021"),
        "/api/v1/works/der-astronaut" => Reply::ok(&doc),
        _ => Reply::error(404),
    })
}

#[tokio::test]
async fn unlisted_policy_accepts_a_region_gap() {
    let server = astronaut(&[]);
    let listed = server.provider();
    let unlisted = server
        .builder()
        .region_policy(RegionPolicy::Unlisted)
        .build()
        .unwrap();
    let report = read(&listed, "de", &["3837155668"]).await;
    assert_eq!(report.entries[0].result, Err(Issue::Mismatch));
    let report = read(&unlisted, "de", &["3837155668"]).await;
    let record = report.entries[0].result.as_ref().unwrap();
    assert_eq!(record.fields.title.as_deref(), Some("Der Astronaut"));
    let recording = recording_id("der-astronaut/richard-barenberg-2021");
    assert_eq!(record.evidence.ids[0], recording);
    assert_eq!(record.evidence.path[0].from, asin("de", "3837155668"));
    assert_eq!(record.evidence.path[0].to, recording);
    assert!(
        !record.evidence.ids.contains(&asin("de", "3837155668")),
        "AudioSilo does not list it, and the record does not claim so"
    );
    assert_eq!(report.entries[0].actual, None);
}

#[tokio::test]
async fn unlisted_policy_rejects_another_asin_for_the_region() {
    let server = astronaut(&[("de", "B0DIFFERNT")]);
    let unlisted = server
        .builder()
        .region_policy(RegionPolicy::Unlisted)
        .build()
        .unwrap();
    let report = read(&unlisted, "de", &["3837155668"]).await;
    assert_eq!(report.entries[0].result, Err(Issue::Mismatch));
}

/// Without attested coverage, a region gap is never shown automatically, but
/// a user can accept it.
#[tokio::test]
async fn region_gap_can_be_reviewed() {
    let server = astronaut(&[]);
    let source = bind(&server.provider());
    let deadline = within(Duration::from_secs(20));
    let fields = host::original("Der Astronaut", "english", "437", &["Reader"]);
    let shelf = host::Shelf::new("de", "3837155668", fields);
    assert_eq!(
        shelf.reasons(&source, deadline).await,
        [
            Reason::MissingMarket,
            Reason::UnverifiedMarket,
            Reason::Unknown(Feature::Product),
            Reason::Unknown(Feature::Narrators),
            Reason::Unknown(Feature::Language),
        ]
    );
    let shown = shelf.display(&source, Mode::AllowSession, deadline).await;
    assert_eq!(shown.selection, Shown::Original);
    shelf.accept(&source, deadline).await;
    let shown = shelf.display(&source, Mode::Review, deadline).await;
    assert_eq!(shown.selection, Shown::Manual);
    let publisher = shown.fields.publisher.as_deref();
    assert_eq!(publisher, Some("Publisher of Record"));
    // The decision does not reach the strict read.
    let report = read(&server.provider(), "de", &["3837155668"]).await;
    assert_eq!(report.entries[0].result, Err(Issue::Mismatch));
}

#[tokio::test]
async fn editions_of_one_work_fetch_it_once() {
    let second = "B0SECOND00";
    let doc = work(
        "book",
        json!([
            recording("rec", &[("us", ASIN)]),
            recording("rec2", &[("us", second)])
        ]),
    );
    let server = Server::start(
        move |target| match target.strip_prefix("/api/v1/lookup?asin=") {
            Some(ASIN) => hit("book", "rec"),
            Some("B0SECOND00") => hit("book", "rec2"),
            _ if target == "/api/v1/works/book" => Reply::ok(&doc),
            _ => Reply::error(404),
        },
    );
    let report = read(&server.provider(), "us", &[ASIN, second]).await;
    assert!(report.complete(), "{report:?}");
    let recordings: Vec<_> = report
        .entries
        .iter()
        .map(|e| e.result.as_ref().unwrap().evidence.ids[0].clone())
        .collect();
    assert_eq!(
        recordings,
        [recording_id("book/rec"), recording_id("book/rec2")]
    );
    assert_eq!(server.count("/api/v1/lookup"), 2);
    assert_eq!(server.count("/api/v1/works/book"), 1);
}

/// audible-rs itself returns `Expired` for a passed deadline before it calls
/// the provider, so this test cannot reach the adapter. The adapter's own
/// guard is covered by `passed_deadline_starts_no_request` (http.rs).
#[tokio::test]
async fn passed_deadline_is_refused_before_the_provider_runs() {
    let server = catalogue(standard());
    let passed = Deadline::new(Duration::ZERO, clock);
    let result = get(
        &bind(&server.provider()),
        "reader",
        require("us").unwrap(),
        &titles(&[ASIN]),
        passed,
    )
    .await;
    assert_eq!(result, Err(Issue::Expired));
    assert!(server.targets().is_empty());
}

#[tokio::test]
async fn stalled_server_expires_within_the_deadline() {
    let server = Server::always(Reply::stalled());
    let started = Instant::now();
    let report = get(
        &bind(&server.provider()),
        "reader",
        require("us").unwrap(),
        &titles(&[ASIN]),
        within(Duration::from_millis(300)),
    )
    .await
    .unwrap();
    assert_eq!(report.interrupted, Some(Issue::Expired));
    assert_eq!(report.entries[0].result, Err(Issue::Expired));
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "{:?}",
        started.elapsed()
    );
}

#[test]
fn origins_are_validated() {
    for good in [
        DEFAULT_ORIGIN,
        "https://meta.audiosilo.app/",
        "http://127.0.0.1:8080",
        "http://localhost:8080/",
        "http://[::1]:8080",
    ] {
        assert!(AudioSilo::builder().origin(good).build().is_ok(), "{good}");
    }
    for bad in [
        "http://meta.audiosilo.app",
        "https://meta.audiosilo.app/api/v1",
        "https://meta.audiosilo.app/?q=1",
        "not a url",
    ] {
        let error = AudioSilo::builder().origin(bad).build().unwrap_err();
        assert!(error.to_string().contains("origin"), "{bad}: {error}");
    }
}

/// AudioSilo's region enum (schema/common.schema.json, `$defs.region`).
const AUDIOSILO_REGIONS: [&str; 11] = [
    "us", "uk", "ca", "au", "de", "fr", "es", "it", "jp", "in", "br",
];

#[test]
fn every_marketplace_is_an_audiosilo_region() {
    for locale in LOCALES {
        assert!(
            AUDIOSILO_REGIONS.contains(&locale.country_code),
            "{} is not an AudioSilo region",
            locale.country_code
        );
    }
}
