//! Live tests against the public AudioSilo catalogue. Ignored by default:
//! `cargo test --locked --test live_audiosilo -- --ignored`.
use audible_rs::{
    application::{
        account::identity::Profiled,
        deadline::Deadlines,
        library::details::{
            Issue, Key, Outcome,
            sources::{Selection, Snapshot, Sources},
        },
    },
    domain::{library::Runtime, marketplace::require},
    installation::CallBudget,
};
use audiosilo_adapter::{AudioSilo, RegionPolicy, SELECTION_ID};
use std::time::Duration;

const US_VOLUME_ONE: &str = "B0CJWTXLPJ";
const UK_VOLUME_ONE: &str = "B0CJX2YVDV";
const VOLUME_ONE_TITLE: &str = "Mushoku Tensei: Jobless Reincarnation, Vol. 1";
/// The German edition of Der Astronaut, listed by AudioSilo only under uk
/// and us.
const ASTRONAUT: &str = "3837155668";

async fn read_with(source: AudioSilo, market: &str, keys: &[Key]) -> Snapshot {
    let selection = Selection::Custom(SELECTION_ID.into());
    let mut sources = Sources::new("live-test", require(market).unwrap()).unwrap();
    sources
        .bind(selection.clone(), Profiled::new("live-test", source))
        .unwrap();
    let budget = CallBudget::new(Duration::from_secs(30), None);
    let snapshot = sources
        .read(selection.clone(), keys, budget.next())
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
        record.revision.as_deref(),
        Some(
            &b"audiosilo:mushoku-tensei-jobless-reincarnation-light-novel-vol-1/cliff-kirk-2023"[..]
        )
    );
    let fields = &record.fields;
    let author = &fields.authors.as_ref().unwrap()[0];
    assert_eq!(author.name.as_deref(), Some("Rifujin na Magonote"));
    assert_eq!(author.id.as_deref(), Some("rifujin-na-magonote"));
    let narrator = &fields.narrators.as_ref().unwrap()[0];
    assert_eq!(narrator.name.as_deref(), Some("Cliff Kirk"));
    assert_eq!(narrator.id.as_deref(), Some("cliff-kirk"));
    assert_eq!(fields.release_date.as_deref(), Some("2023-09-26"));
    assert_eq!(fields.runtime, Some(Runtime::Minutes(437)));
    assert_eq!(fields.isbn.as_deref(), Some("9798888439524"));
    assert_eq!(fields.language.as_deref(), Some("en"));
    assert!(fields.images.as_ref().unwrap()["cover"].starts_with("https://"));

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
    assert_title(entry, "Der Astronaut");
    let fields = &entry.result.as_ref().unwrap().fields;
    assert_eq!(fields.language.as_deref(), Some("de"));
}
