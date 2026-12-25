//! Choose where to test a counter-specific hypothesis, not what to optimize.
use super::{BTreeMap, CaseReport, Serialize};

const WIDTH: usize = 120;

#[derive(Serialize)]
pub(super) struct Experiment {
    pub eligible: usize,
    pub recorded: usize,
    pub windows: Vec<Pick>,
}

#[derive(Serialize)]
pub(super) struct Pick {
    pub active: usize,
    pub first: u64,
    pub game: String,
    pub last: u64,
    pub mean_ns: f64,
    pub per_frame: f64,
    pub role: &'static str,
    pub route_per_frame: f64,
    pub workload: super::workload::Workload,
}

struct Route<'a> {
    case: &'a CaseReport,
    counts: &'a [u64],
    total: u128,
    peak: u64,
    start: usize,
}

// A 120-frame sum of JS-safe counters fits in u64; complete routes need u128.
fn windows(values: &[u64]) -> impl Iterator<Item = (usize, u64)> + '_ {
    let mut sum = values[..WIDTH].iter().sum::<u64>();
    (0..=values.len() - WIDTH).map(move |i| {
        if i > 0 {
            sum = sum - values[i - 1] + values[i + WIDTH - 1];
        }
        (i, sum)
    })
}

impl<'a> Route<'a> {
    fn new(case: &'a CaseReport, counts: &'a [u64]) -> Self {
        let (mut start, mut peak) = (0, 0);
        for (i, n) in windows(counts) {
            if n > peak {
                (start, peak) = (i, n);
            }
        }
        Self {
            case,
            counts,
            total: counts.iter().copied().map(u128::from).sum(),
            peak,
            start,
        }
    }

    fn pick(&self, role: &'static str, i: usize) -> Pick {
        let work = &self.counts[i..i + WIDTH];
        let ns = &self.case.ns.as_array().unwrap()[i..i + WIDTH];
        let first = self.case.first + i as u64;
        Pick {
            workload: self.case.workload.window(&self.case.counters, i..i + WIDTH),
            role,
            game: self.case.name.clone(),
            first,
            last: first + WIDTH as u64 - 1,
            active: work.iter().filter(|&&n| n != 0).count(),
            per_frame: work.iter().sum::<u64>() as f64 / WIDTH as f64,
            route_per_frame: self.total as f64 / self.counts.len() as f64,
            mean_ns: ns.iter().map(|v| v.as_f64().unwrap()).sum::<f64>() / WIDTH as f64,
        }
    }

    // Prefer busy scenes to boot/idle frames when looking for collateral cost.
    // The guard tests low exposure; it is NOT a matched control for other work.
    fn guard(&self) -> Option<Pick> {
        let ns = self.case.ns.as_array().unwrap();
        let twice_ns = |i: usize| (2. * ns[i].as_f64().unwrap()) as u64;
        let mut time = 0u64;
        let mut best = None;
        for (i, n) in windows(self.counts) {
            if i == 0 {
                time = (0..WIDTH).map(twice_ns).sum();
            } else {
                time = time - twice_ns(i - 1) + twice_ns(i + WIDTH - 1);
            }
            if i.abs_diff(self.start) >= WIDTH
                && n * 10 <= self.peak
                && best.is_none_or(|(_, max)| time > max)
            {
                best = Some((i, time));
            }
        }
        best.map(|(i, _)| self.pick("Guard", i))
    }
}

fn plan(cases: &[CaseReport], key: &str, recorded: usize) -> Experiment {
    let routes: Vec<_> = cases
        .iter()
        .filter_map(|case| {
            let counts = case.counters.get(key)?;
            (counts.len() >= WIDTH).then(|| Route::new(case, counts))
        })
        .collect();
    let mut experiment = Experiment {
        recorded,
        eligible: routes.len(),
        windows: vec![],
    };
    let Some(stress) = routes.iter().filter(|r| r.peak > 0).max_by(|a, b| {
        a.peak
            .cmp(&b.peak)
            .then_with(|| b.case.name.cmp(&a.case.name))
    }) else {
        return experiment;
    };
    experiment.windows.push(stress.pick("Stress", stress.start));
    // Confirm elsewhere on a route with high sustained exposure. Products
    // fit u128: at most 10^6 frames per route, each count below 2^53.
    if let Some(repeat) = routes
        .iter()
        .filter(|r| r.case.name != stress.case.name && r.peak > 0)
        .max_by(|a, b| {
            (a.total * b.counts.len() as u128)
                .cmp(&(b.total * a.counts.len() as u128))
                .then_with(|| b.case.name.cmp(&a.case.name))
        })
    {
        experiment.windows.push(repeat.pick("Repeat", repeat.start));
    }
    experiment.windows.extend(stress.guard());
    experiment
}

pub(super) fn plans(cases: &[CaseReport], focus: Option<&str>) -> BTreeMap<String, Experiment> {
    let mut coverage = BTreeMap::new();
    for case in cases {
        for key in case.counters.keys() {
            *coverage.entry(key.as_str()).or_insert(0usize) += 1;
        }
    }
    // A capture can have disjoint counter sets. Bound report size even then.
    let mut keys: Vec<_> = coverage.into_iter().collect();
    keys.sort_by_key(|&(key, n)| (Some(key) != focus, std::cmp::Reverse(n)));
    keys.into_iter()
        .take(768)
        .map(|(key, n)| (key.to_owned(), plan(cases, key, n)))
        .collect()
}
