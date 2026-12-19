//! Offline tests: the adapter against a local fixture server.
use audible_application::{
    deadline::Deadline,
    library::details::{Issue, Key, Record, Report, get},
};
use audible_domain::{
    library::Runtime,
    marketplace::{LOCALES, require},
};
use audiosilo_adapter::{AudioSilo, Builder, DEFAULT_ORIGIN, RegionPolicy};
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

async fn read_keys(source: &AudioSilo, market: &str, keys: &[Key]) -> Report {
    get(
        source,
        require(market).unwrap(),
        keys,
        within(Duration::from_secs(20)),
    )
    .await
    .unwrap()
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
    assert_eq!(record.revision.as_deref(), Some(&b"audiosilo:book/rec"[..]));

    let fields = &record.fields;
    assert_eq!(fields.title.as_deref(), Some("Test"));
    assert_eq!(fields.subtitle.as_deref(), Some(""), "explicit empty kept");
    assert_eq!(
        fields.description.as_deref(),
        Some("Community-written text.")
    );
    assert_eq!(fields.language.as_deref(), Some("en"), "recording first");
    assert_eq!(fields.runtime, Some(Runtime::Minutes(437)));
    assert_eq!(fields.publisher.as_deref(), Some("Publisher of Record"));
    assert_eq!(fields.release_date.as_deref(), Some("2023-09"));
    assert_eq!(fields.isbn.as_deref(), Some("9798888439524"));
    assert_eq!(
        fields.images.as_ref().unwrap()["cover"],
        "https://m.media-amazon.com/images/I/91ae0OAgZtL.jpg"
    );
    assert_eq!(fields.categories, None, "genres are not categories");
    assert_eq!(fields.contributors, None);

    let authors = fields.authors.as_ref().unwrap();
    let names: Vec<_> = authors.iter().map(|a| a.name.as_deref()).collect();
    assert_eq!(names, [Some("Writer"), None, Some("")]);
    assert_eq!(authors[1].id.as_deref(), Some("nameless"));
    assert!(authors.iter().all(|a| a.role.is_none()));
    let narrators = fields.narrators.as_ref().unwrap();
    assert_eq!(narrators[0].name.as_deref(), Some("Reader"));
    assert_eq!(narrators[0].id.as_deref(), Some("reader"));

    let series = fields.series.as_ref().unwrap();
    let positions: Vec<_> = series.iter().map(|s| s.position.as_deref()).collect();
    assert_eq!(positions, [Some("2.5"), Some("3"), Some("1")]);
    assert_eq!(
        series[2].id.as_deref(),
        Some("alt"),
        "variant order kept last"
    );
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
    rec.as_object_mut().unwrap().remove("language");
    let server = catalogue(work("book", json!([rec])));
    let fields = one(&server.provider(), "us").await.unwrap().fields;
    assert_eq!(fields.isbn, None, "several ISBNs");
    assert_eq!(fields.images, None, "javascript: cover");
    assert_eq!(fields.runtime, None, "fractional runtime");
    assert_eq!(fields.language.as_deref(), Some("de"), "work language");

    let mut rec = recording("rec", &[("us", ASIN)]);
    rec["isbn"] = json!([]);
    rec["cover_url"] = json!("http://m.media-amazon.com/images/I/x.jpg");
    let server = catalogue(work("book", json!([rec])));
    let fields = one(&server.provider(), "us").await.unwrap().fields;
    assert_eq!(fields.isbn, None, "no ISBN");
    assert_eq!(fields.images, None, "plain http cover");

    // The checked URL is returned, not the raw text around it.
    let mut rec = recording("rec", &[("us", ASIN)]);
    rec["cover_url"] = json!(" https://exa\tmple.com/x\n.jpg ");
    let server = catalogue(work("book", json!([rec])));
    let fields = one(&server.provider(), "us").await.unwrap().fields;
    let cover = fields
        .images
        .as_ref()
        .and_then(|images| images.get("cover"));
    assert_eq!(cover.map(String::as_str), Some("https://example.com/x.jpg"));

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
    assert_eq!(report.entries[0].result, Err(Issue::Mismatch));
    assert!(server.targets().is_empty());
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

async fn batch_stops_on(status: u16) {
    let server = Server::always(Reply::error(status).header("Retry-After", "1"));
    let asins: Vec<String> = (0..12).map(|n| format!("B{n:09}")).collect();
    let asins: Vec<&str> = asins.iter().map(String::as_str).collect();
    let report = read(&server.provider(), "us", &asins).await;
    assert_eq!(report.interrupted, Some(Issue::Unavailable), "{status}");
    assert_eq!(results(&report), vec![Err(Issue::Unavailable); 12]);
    assert!(!report.complete());
    // Only the lookups already in flight when the first answer arrived.
    let lookups = server.count("/api/v1/lookup");
    assert!((1..=4).contains(&lookups), "{status}: {lookups} lookups");
    assert_eq!(server.count("/api/v1/works/"), 0);
}

#[tokio::test]
async fn rate_limit_stops_the_batch() {
    batch_stops_on(429).await;
}

#[tokio::test]
async fn unavailable_service_stops_the_batch() {
    batch_stops_on(503).await;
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
    assert_eq!(report.interrupted, Some(Issue::Unavailable));
    assert!(report.entries[0].result.is_ok(), "{report:?}");
    assert_eq!(report.entries[1].result, Err(Issue::Unavailable));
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
    assert_eq!(record.revision.as_deref(), Some(&b"audiosilo:book/rec"[..]));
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
    assert_eq!(
        record.revision.as_deref(),
        Some(&b"audiosilo:der-astronaut/richard-barenberg-2021"[..])
    );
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
    let revisions: Vec<_> = report
        .entries
        .iter()
        .map(|e| e.result.as_ref().unwrap().revision.clone().unwrap())
        .collect();
    assert_eq!(
        revisions,
        [
            b"audiosilo:book/rec".to_vec(),
            b"audiosilo:book/rec2".to_vec()
        ]
    );
    assert_eq!(server.count("/api/v1/lookup"), 2);
    assert_eq!(server.count("/api/v1/works/book"), 1);
}

/// audible-rs's `get` itself returns `Expired` for a passed deadline before
/// it calls the provider, so this test cannot reach the adapter. The
/// adapter's own guard is covered by the unit tests
/// `answer_with_a_passed_deadline_starts_no_request` (lib.rs) and
/// `passed_deadline_starts_no_request` (http.rs).
#[tokio::test]
async fn passed_deadline_is_refused_before_the_provider_runs() {
    let server = catalogue(standard());
    let passed = Deadline::new(Duration::ZERO, clock);
    let result = get(
        &server.provider(),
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
        &server.provider(),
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
