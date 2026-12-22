//! Looks up title ASINs in the live AudioSilo catalogue through audible-rs.
//!
//! `cargo run --example lookup -- <market> <ASIN>... [--unlisted]`
use audible_application::{
    deadline::Deadline,
    library::details::{Key, Provider, Record, flow::Binding, get},
};
use audible_domain::{library::metadata::Contributor, marketplace::require};
use audiosilo_adapter::{AudioSilo, RegionPolicy, SELECTION_ID, capabilities};
use std::{
    process::ExitCode,
    sync::{Arc, OnceLock},
    time::{Duration, Instant},
};

const READER: &str = "example";

/// The host's monotonic clock, against which deadlines are measured.
fn clock() -> Duration {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed()
}

fn main() -> ExitCode {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let unlisted = args.iter().any(|arg| arg == "--unlisted");
    args.retain(|arg| arg != "--unlisted");
    let Some((market, asins)) = args.split_first().filter(|(_, asins)| !asins.is_empty()) else {
        eprintln!("usage: lookup <market> <ASIN>... [--unlisted]");
        return ExitCode::from(2);
    };
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("a Tokio runtime");
    match runtime.block_on(run(market, asins, unlisted)) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::FAILURE
        }
    }
}

/// Whether every ASIN was answered, if only by "not in the catalogue".
async fn run(
    market: &str,
    asins: &[String],
    unlisted: bool,
) -> Result<bool, Box<dyn std::error::Error>> {
    let policy = if unlisted {
        RegionPolicy::Unlisted
    } else {
        RegionPolicy::Listed
    };
    let provider = AudioSilo::builder().region_policy(policy).build()?;
    // A public, credential-free source: no profile or installation needed.
    let lookup = Some(Arc::new(provider) as Arc<dyn Provider>);
    let binding = Binding::public(SELECTION_ID, capabilities(), lookup, None);
    let keys: Vec<Key> = asins.iter().map(|asin| Key::Title(asin.clone())).collect();
    let deadline = Deadline::new(clock() + Duration::from_secs(30), clock);
    let report = get(&binding, READER, require(market)?, &keys, deadline).await?;
    println!("market: {}", report.market.country_code);
    println!("complete: {}", report.complete());
    if let Some(issue) = report.interrupted {
        println!("interrupted: {issue}");
    }
    for entry in &report.entries {
        println!();
        println!("requested: {:?}", entry.requested);
        println!("actual: {:?}", entry.actual);
        match &entry.result {
            Ok(record) => show(record),
            Err(issue) => println!("result: {issue} ({issue:?})"),
        }
    }
    Ok(report.complete())
}

fn show(record: &Record) {
    let fields = &record.fields;
    let names = |people: &Option<Vec<Contributor>>| {
        people
            .iter()
            .flatten()
            .filter_map(|person| person.name.as_deref())
            .collect::<Vec<_>>()
            .join(", ")
    };
    println!("title: {}", fields.title.as_deref().unwrap_or("-"));
    println!("authors: {}", names(&fields.authors));
    println!("narrators: {}", names(&fields.narrators));
    for series in fields.series.iter().flatten() {
        println!(
            "series: {} #{}",
            series.name.as_deref().unwrap_or("-"),
            series.position.as_deref().unwrap_or("-")
        );
    }
    if let Some(runtime) = &fields.runtime {
        println!("runtime: {} {:?}", runtime.original, runtime.unit);
    }
    println!("release date: {:?}", fields.release_date);
    println!("isbns: {:?}", fields.isbns);
    for id in &record.evidence.ids {
        println!(
            "id: {} {} {} ({:?})",
            id.issuer, id.scheme, id.value, id.scope
        );
    }
    println!("regions: {:?}", record.evidence.regions);
}
