//! Offline timeline comparison and bounded event queries. The same analyzer
//! consumes explicitly opted-in timeline captures from a frozen case.
use std::collections::VecDeque;
use std::fs::File;
use std::io::{self, BufReader, Write};
use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Arg, ArgMatches, Command, value_parser};
use retroflux_trace::execution::Action;
use retroflux_trace::investigate::Target;
use retroflux_trace::timeline::{Event, Kind, Reader, Record};
use serde_json::{Value, json};

use crate::AppResult;

pub fn command() -> Command {
    Command::new("timeline")
        .about("Inspect or compare hardware events and mapped accesses (JSON)")
        .arg(
            Arg::new("reference")
                .long("reference")
                .required(true)
                .value_parser(value_parser!(PathBuf)),
        )
        .arg(
            Arg::new("candidate")
                .long("candidate")
                .value_parser(value_parser!(PathBuf)),
        )
        .arg(
            Arg::new("at")
                .long("at")
                .value_parser(value_parser!(u64))
                .help("Inclusive ending tick (default: first difference or end)"),
        )
        .arg(
            Arg::new("before")
                .long("before")
                .value_parser(value_parser!(u64))
                .help("Look back this many ticks, inclusive"),
        )
        .arg(
            Arg::new("component")
                .long("component")
                .help("Show one hardware component or bus space; still compare all events"),
        )
        .arg(Arg::new("activity").long("activity").requires("component").value_parser(value_parser!(u64))
            .help("Show only execution records explicitly linked to this component and activity ID"))
        .arg(
            Arg::new("limit")
                .long("limit")
                .value_parser(value_parser!(u32).range(1..=64))
                .default_value("8"),
        )
}

pub fn run(args: &ArgMatches) -> ExitCode {
    let mut report = match inspect(args) {
        Ok(value) => value,
        Err(error) => json!({"status":"blocked","error":error.to_string()}),
    };
    report["schema"] = json!("retroflux.timeline-report.v1");
    if writeln!(io::stdout().lock(), "{report}").is_err() {
        return ExitCode::from(2);
    }
    ExitCode::from(match report["status"].as_str() {
        Some("blocked") => 2,
        Some("different") => 1,
        _ => 0,
    })
}

type Input = Reader<BufReader<File>>;

fn inspect(args: &ArgMatches) -> AppResult<Value> {
    let open = |path: &PathBuf| Reader::new(BufReader::new(File::open(path)?));
    let left = open(args.get_one("reference").unwrap())?;
    let right = args.get_one("candidate").map(open).transpose()?;
    analyze(
        left,
        right,
        Query {
            at: args.get_one::<u64>("at").copied(),
            before: args.get_one::<u64>("before").copied(),
            component: args.get_one::<String>("component").map(String::as_str),
            activity: args.get_one::<u64>("activity").copied(),
            limit: *args.get_one::<u32>("limit").unwrap() as usize,
            ..Default::default()
        },
    )
}

#[derive(Default)]
struct Query<'a> {
    at: Option<u64>,
    before: Option<u64>,
    component: Option<&'a str>,
    activity: Option<u64>,
    limit: usize,
    case: Option<(u64, u64, u64)>,
    target: Option<Target>,
}

#[derive(Default)]
struct Side {
    history: VecDeque<Record>,
    end: u64,
    last_frame: u32,
    writes: u32,
    last_write: Option<Record>,
    last_mutation: Option<Record>,
    fetch: Option<Record>,
    fetch_before_write: Option<Record>,
}

impl Side {
    fn observe(
        &mut self,
        record: Record,
        query: &Query,
        include: bool,
        mismatch: bool,
    ) -> AppResult<()> {
        self.last_frame = record.frame;
        if let Some((first, last, through)) = query.case {
            let frame = u64::from(record.frame);
            if !(first..=last).contains(&frame) {
                return Err("timeline frame outside capture window".into());
            }
            if frame <= through
                && let Some(Target::Physical(target)) = query.target
                && let Event::Execution {
                    action: Action::Mutation { location, .. },
                    ..
                } = &record.event
                && target.region == location.region
                && target.offset == location.offset
            {
                self.last_mutation = Some(record.clone());
            }
            if frame <= through
                && let Event::Bus {
                    kind,
                    location,
                    address,
                    ..
                } = &record.event
            {
                let matched = match query.target {
                    Some(Target::Address(a)) => a == *address,
                    Some(Target::Physical(p)) => location
                        .as_ref()
                        .is_some_and(|l| l.offset == p.offset && l.region == p.region),
                    None => false,
                };
                if *kind == Kind::Write && matched {
                    self.writes += 1;
                    self.last_write = Some(record.clone());
                    self.fetch_before_write = self.fetch.clone();
                }
                if *kind == Kind::Fetch {
                    self.fetch = Some(record.clone());
                }
            }
        }
        if !include {
            return Ok(());
        }
        self.end = record.ticks;
        let component = match &record.event {
            Event::Execution { component, .. }
            | Event::Rate { component, .. }
            | Event::Hardware { component, .. }
            | Event::Point { component, .. } => component,
            Event::Bus { space, .. } => space,
        };
        if query.component.is_none_or(|name| name == component)
            && query.activity.is_none_or(
                |id| matches!(&record.event,Event::Execution{activity,..} if *activity==id),
            )
        {
            self.history.push_back(record);
            if self.history.len() > query.limit + usize::from(mismatch && query.case.is_some()) {
                self.history.pop_front();
            }
        }
        Ok(())
    }
    fn report(mut self, query: &Query) -> Value {
        let end = query.at.unwrap_or(self.end);
        let first = end.saturating_sub(query.before.unwrap_or(u64::MAX));
        self.history.retain(|record| record.ticks >= first);
        let mut value =
            json!({"history":self.history,"at":end,"last_captured_frame":self.last_frame});
        if let Some((_, _, through)) = query.case {
            value["window"] = json!({"through_frame":through,"last_captured_frame":self.last_frame,
                "writes":self.writes,"last_write":self.last_write,"last_mutation":self.last_mutation,"fetch_before_write":self.fetch_before_write});
        }
        value
    }
}

fn analyze(mut left: Input, mut right: Option<Input>, query: Query) -> AppResult<Value> {
    let header = left.header().clone();
    let comparing = right.is_some();
    if let Some(b) = right.as_ref().map(Reader::header)
        && (header.domain != b.domain
            || header.clock != b.clock
            || header.stream != b.stream
            || header.count != b.count)
    {
        return Err("different timeline domains, clocks, streams or budgets".into());
    }
    let mut a = Side::default();
    let mut b = Side::default();
    let mut first = None;
    let mut difference = Value::Null;
    for i in 1..=header.count {
        let x = left.next().ok_or("short reference timeline")??;
        let before_difference = first.is_none();
        let include = |tick| query.at.map_or(before_difference, |end| tick <= end);
        if let Some(reader) = &mut right {
            let y = reader.next().ok_or("short candidate timeline")??;
            if before_difference && x != y {
                first = Some(i);
                difference = json!({"reference":x,"candidate":y});
            }
            let keep = include(y.ticks);
            b.observe(y, &query, keep, first == Some(i))?;
        }
        let keep = include(x.ticks);
        a.observe(x, &query, keep, first == Some(i))?;
    }
    let status = match (comparing, first) {
        (false, _) => "observed",
        (_, Some(_)) => "different",
        _ => "matched",
    };
    let next = query.case.map(|(_, _, through)| {
        if u64::from(a.last_frame.min(b.last_frame)) < through {
            "increase_events_or_reduce_lookback"
        } else if query.target.is_some() && (a.writes == 0 || b.writes == 0) {
            "check_mapping_and_extend_window"
        } else if first == Some(1) {
            "increase_lookback"
        } else {
            "inspect_timeline"
        }
    });
    let mut value = json!({
        "format":header.schema, "domain":header.domain, "stream":header.stream,
        "clock":header.clock, "count":header.count, "status":status,
        "first_difference":first, "difference":difference,
        "reference":a.report(&query)
    });
    if let Some(next) = next {
        value["next"] = json!(next);
    }
    if comparing {
        value["candidate"] = b.report(&query);
    }
    Ok(value)
}

#[cfg(unix)]
pub(crate) fn for_case(
    left: Input,
    right: Input,
    window: &crate::trace::captured::Window<'_>,
    target: Option<Target>,
    history: usize,
) -> AppResult<Value> {
    analyze(
        left,
        Some(right),
        Query {
            case: Some((window.first, window.frames, window.divergent)),
            target,
            limit: history,
            ..Default::default()
        },
    )
}
