//! Looks up title ASINs in the live AudioSilo catalogue through audible-rs.
//!
//! `cargo run --example lookup -- <market> <ASIN>... [--unlisted]`
use audible_rs::{
    application::{
        account::identity::Profiled,
        deadline::Deadlines,
        library::details::{
            Key, Record,
            sources::{Selection, Sources},
        },
    },
    domain::{library::metadata::Contributor, marketplace::require},
    installation::CallBudget,
};
use audiosilo_adapter::{AudioSilo, RegionPolicy, SELECTION_ID};
use std::{process::ExitCode, time::Duration};

const PROFILE: &str = "example";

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
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::FAILURE
        }
    }
}

async fn run(
    market: &str,
    asins: &[String],
    unlisted: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let policy = if unlisted {
        RegionPolicy::Unlisted
    } else {
        RegionPolicy::Listed
    };
    let provider = AudioSilo::builder().region_policy(policy).build()?;
    let selection = Selection::Custom(SELECTION_ID.into());
    let mut sources = Sources::new(PROFILE, require(market)?)?;
    sources.bind(selection.clone(), Profiled::new(PROFILE, provider))?;
    let keys: Vec<Key> = asins.iter().map(|asin| Key::Title(asin.clone())).collect();
    let budget = CallBudget::new(Duration::from_secs(30), None);
    let snapshot = sources.read(selection, &keys, budget.next()).await?;
    let report = snapshot.report;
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
    Ok(())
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
    println!("runtime: {:?}", fields.runtime);
    println!(
        "release date: {}",
        fields.release_date.as_deref().unwrap_or("-")
    );
    if let Some(revision) = &record.revision {
        println!("revision: {}", String::from_utf8_lossy(revision));
    }
}
