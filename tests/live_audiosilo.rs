//! Live tests against the public AudioSilo catalogue. Ignored by default:
//! `cargo test --locked --test live_audiosilo -- --ignored`.
mod host;

use audible_application::{
    account::identity::Profiled,
    deadline::Deadline,
    library::details::{
        Issue, Key, Outcome,
        display::{Mode, Selection as Shown},
        flow::Binding,
        sources::{Selection, Snapshot, Sources},
    },
};
use audible_domain::{
    library::metadata::{comparison::Reason, fields::Date},
    marketplace::require,
};
use audiosilo_adapter::{AudioSilo, RegionPolicy, SELECTION_ID, capabilities};
use std::{
    sync::{Arc, OnceLock},
    time::{Duration, Instant},
};

const US_VOLUME_ONE: &str = "B0CJWTXLPJ";
const UK_VOLUME_ONE: &str = "B0CJX2YVDV";
const VOLUME_ONE_TITLE: &str = "Mushoku Tensei: Jobless Reincarnation, Vol. 1";
/// The German edition of Der Astronaut, listed by AudioSilo only under uk
/// and us.
const ASTRONAUT: &str = "3837155668";

/// The host's monotonic clock, against which deadlines are measured.
fn clock() -> Duration {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed()
}

async fn read_with(source: AudioSilo, market: &str, keys: &[Key]) -> Snapshot {
    let selection = Selection::Custom(SELECTION_ID.into());
    let mut sources = Sources::new("live-test", require(market).unwrap()).unwrap();
    sources
        .bind(selection.clone(), Profiled::new("live-test", source))
        .unwrap();
    let deadline = Deadline::new(clock() + Duration::from_secs(30), clock);
    let snapshot = sources
        .read(selection.clone(), keys, deadline)
        .await
        .unwrap();
    assert_eq!(snapshot.source, selection);
    assert_eq!(snapshot.report.interrupted, None, "{:?}", snapshot.report);
    assert!(!snapshot.report.unexpected);
    assert!(
        snapshot
            .report
            .entries
            .iter()
            .map(|entry| &entry.requested)
            .eq(keys)
    );
    snapshot
}

async fn read(market: &str, keys: &[Key]) -> Snapshot {
    read_with(AudioSilo::new().unwrap(), market, keys).await
}

fn titles(asins: &[&str]) -> Vec<Key> {
    asins
        .iter()
        .map(|asin| Key::Title((*asin).into()))
        .collect()
}

fn assert_title(entry: &Outcome, title: &str) {
    assert_eq!(entry.actual.as_ref(), Some(&entry.requested));
    let fields = &entry.result.as_ref().unwrap().fields;
    assert_eq!(fields.title.as_deref(), Some(title));
}

#[tokio::test]
#[ignore = "queries the live public AudioSilo catalogue"]
async fn reads_real_audiobooks_and_reports_missing_asin() {
    let keys = titles(&[
        US_VOLUME_ONE,
        "B0D5JN2RH2",
        "B0DP3CQC6N",
        "B0GX9T26CV",
        "ZZZZZ99999",
    ]);
    let snapshot = read("us", &keys).await;
    assert!(snapshot.report.complete());
    let entries = &snapshot.report.entries;
    assert_title(&entries[0], VOLUME_ONE_TITLE);
    assert_title(
        &entries[1],
        "Mushoku Tensei: Jobless Reincarnation, Vol. 18",
    );
    assert_title(
        &entries[2],
        "Mushoku Tensei: Jobless Reincarnation - Recollections",
    );
    assert_title(
        &entries[3],
        "Frieren: Beyond Journey's End -Prelude-, Vol. 1",
    );
    assert_eq!(entries[4].result, Err(Issue::Missing));
    assert_eq!(entries[4].actual, None);

    let record = entries[0].result.as_ref().unwrap();
    assert_eq!(
        record.evidence.ids[0].value,
        "mushoku-tensei-jobless-reincarnation-light-novel-vol-1/cliff-kirk-2023"
    );
    let fields = &record.fields;
    let author = &fields.authors.as_ref().unwrap()[0];
    assert_eq!(author.name.as_deref(), Some("Rifujin na Magonote"));
    assert_eq!(author.ids[0].value, "rifujin-na-magonote");
    let narrator = &fields.narrators.as_ref().unwrap()[0];
    assert_eq!(narrator.name.as_deref(), Some("Cliff Kirk"));
    assert_eq!(narrator.ids[0].value, "cliff-kirk");
    assert_eq!(fields.release_date, Some(Date::Day(2023, 9, 26)));
    assert_eq!(fields.runtime.as_ref().unwrap().original, "437");
    assert_eq!(fields.isbns.as_ref().unwrap()[0].original, "9798888439524");
    assert_eq!(fields.spoken.as_ref().unwrap()[0].original, "en");
    assert_eq!(fields.abridged, Some(false));
    assert!(fields.display().images["cover"].starts_with("https://"));

    let recollections = &entries[2].result.as_ref().unwrap().fields;
    assert_eq!(
        recollections.series.as_ref().unwrap()[0]
            .position
            .as_deref(),
        Some("27")
    );
    let frieren = &entries[3].result.as_ref().unwrap().fields;
    assert_eq!(
        frieren.authors.as_ref().unwrap()[0].name.as_deref(),
        Some("Mei Hachimoku")
    );
    assert_eq!(frieren.publisher.as_deref(), Some("Yen Audio"));
}

#[tokio::test]
#[ignore = "queries the live public AudioSilo catalogue"]
async fn accepts_uk_asin_and_rejects_us_asin_for_same_work() {
    let keys = titles(&[UK_VOLUME_ONE, US_VOLUME_ONE]);
    let snapshot = read("uk", &keys).await;
    let entries = &snapshot.report.entries;
    assert_title(&entries[0], VOLUME_ONE_TITLE);
    assert_eq!(entries[1].result, Err(Issue::Mismatch));
    assert_eq!(entries[1].actual, None);
}

#[tokio::test]
#[ignore = "queries the live public AudioSilo catalogue"]
async fn region_gap_needs_the_unlisted_policy() {
    let keys = titles(&[ASTRONAUT]);
    let listed = read("de", &keys).await;
    assert_eq!(listed.report.entries[0].result, Err(Issue::Mismatch));

    let unlisted = AudioSilo::builder()
        .region_policy(RegionPolicy::Unlisted)
        .build()
        .unwrap();
    let snapshot = read_with(unlisted, "de", &keys).await;
    assert!(snapshot.report.complete());
    let entry = &snapshot.report.entries[0];
    assert_eq!(entry.actual, None, "accepted by the link, not a listing");
    let fields = &entry.result.as_ref().unwrap().fields;
    assert_eq!(fields.title.as_deref(), Some("Der Astronaut"));
    assert_eq!(fields.spoken.as_ref().unwrap()[0].original, "de");
}

/// The values are those of Audible's German catalogue.
#[tokio::test]
#[ignore = "queries the live public AudioSilo catalogue"]
async fn region_gap_can_be_reviewed() {
    let provider = Arc::new(AudioSilo::new().unwrap());
    let source = Binding::public(SELECTION_ID, capabilities(), Some(provider), None);
    let deadline = Deadline::new(clock() + Duration::from_secs(30), clock);
    let cast = ["Richard Barenberg"];
    let fields = host::original("Der Astronaut", "german", "1096", &cast);
    let shelf = host::Shelf::new("de", ASTRONAUT, fields);
    let reasons = shelf.reasons(&source, deadline).await;
    assert!(reasons.contains(&Reason::MissingMarket), "{reasons:?}");
    let differs = |r: &Reason| matches!(r, Reason::Difference(_) | Reason::Conflict);
    assert!(!reasons.iter().any(differs), "{reasons:?}");
    shelf.accept(&source, deadline).await;
    let shown = shelf.display(&source, Mode::Review, deadline).await;
    assert_eq!(shown.selection, Shown::Manual);
}

/// AudioSilo lists both ASINs for `us` on one recording of 11/22/63.
#[tokio::test]
#[ignore = "queries the live public AudioSilo catalogue"]
async fn reads_every_asin_of_one_region() {
    let snapshot = read("us", &titles(&["B0060NRXB0", "B005UR3VFO"])).await;
    assert!(snapshot.report.complete(), "{:?}", snapshot.report);
    let ids: Vec<_> = snapshot
        .report
        .entries
        .iter()
        .map(|entry| &entry.result.as_ref().unwrap().evidence.ids[0])
        .collect();
    assert_eq!(ids[0].value, "11-22-63/craig-wasson-2011");
    assert_eq!(ids[0], ids[1]);
}
