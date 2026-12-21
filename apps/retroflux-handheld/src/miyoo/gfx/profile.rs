//! One bounded, chronological trace. Sort scratch columns only after the worker exits.
use std::io::{BufWriter, Write};
use std::time::Instant;

use retroflux_video::FrameTiming;

#[derive(Clone, Copy)]
pub struct Submission {
    pub frame: FrameTiming,
    pub start: Instant,
    pub drawn: Instant,
    pub queued: Instant,
}

pub(super) struct Blit {
    pub acquired: Instant,
    pub copied: Instant,
    pub flushed: Instant,
    pub submitted: Instant,
    pub ready: Instant,
}

const LIMIT: usize = 4096;
const LABELS: [&str; 15] = [
    "step",
    "dispatch",
    "draw",
    "handoff",
    "mailbox",
    "copy",
    "flush",
    "submit",
    "fence",
    "pan",
    "draw_to_pan",
    "age",
    "sample_interval",
    "publish_interval",
    "interval",
];
struct Row {
    sequence: u64,
    elapsed: u64,
    continuous: bool,
    us: [u64; LABELS.len()],
}

#[derive(Default)]
pub(super) struct Profile {
    rows: Vec<Row>,
    origin: Option<Instant>,
    previous: Option<(FrameTiming, Instant)>,
    omitted: usize,
}

impl Profile {
    pub fn record(&mut self, s: Submission, b: Blit, end: Instant) {
        if self.rows.len() == LIMIT {
            self.omitted += 1;
            return;
        }
        if self.rows.is_empty() {
            self.rows.reserve_exact(LIMIT);
        }
        let origin = *self.origin.get_or_insert(s.frame.sampled);
        let last = self.previous.replace((s.frame, end));
        let continuous = last.is_some_and(|(prior, _)| s.frame.sequence > prior.sequence);
        let (prior, previous) = if continuous {
            last.unwrap()
        } else {
            (s.frame, end)
        };
        self.rows.push(Row {
            sequence: s.frame.sequence,
            continuous,
            elapsed: end.duration_since(origin).as_micros() as u64,
            us: [
                s.frame.published - s.frame.sampled,
                s.start - s.frame.published,
                s.drawn - s.start,
                s.queued - s.drawn,
                b.acquired - s.queued,
                b.copied - b.acquired,
                b.flushed - b.copied,
                b.submitted - b.flushed,
                b.ready - b.submitted,
                end - b.ready,
                end - s.start,
                end - s.frame.sampled,
                s.frame.sampled - prior.sampled,
                s.frame.published - prior.published,
                end - previous,
            ]
            .map(|d| d.as_micros() as u64),
        });
    }

    pub fn break_interval(&mut self) {
        self.previous = None;
    }

    pub fn report(&self, path: Option<&std::ffi::OsStr>) {
        eprintln!(
            "Video MI_GFX: {} gameplay frames, {} omitted; us (p50/p95/p99/max)",
            self.rows.len(),
            self.omitted
        );
        let gaps = self
            .rows
            .windows(2)
            .filter(|pair| pair[1].continuous)
            .map(|pair| pair[1].sequence - pair[0].sequence - 1)
            .sum::<u64>();
        let slow = self
            .rows
            .iter()
            .filter(|r| r.us[LABELS.len() - 1] > 25_000)
            .count();
        eprintln!("Video: {gaps} missing publications between pans, {slow} intervals over 25 ms");
        for (column, label) in LABELS.iter().enumerate() {
            let mut values: Vec<_> = self
                .rows
                .iter()
                .filter(|row| row.continuous || !label.ends_with("interval"))
                .map(|r| r.us[column])
                .collect();
            if values.is_empty() {
                continue;
            }
            values.sort_unstable();
            let [median, p95, p99] = [50, 95, 99].map(|p| values[values.len() * p / 100]);
            eprintln!(
                "Video {label}: {median}/{p95}/{p99}/{}",
                values[values.len() - 1]
            );
        }
        if let Some(path) = path
            && let Err(err) = self.save(path)
        {
            eprintln!("Video: could not save MI_GFX trace: {err}");
        }
    }

    fn save(&self, path: &std::ffi::OsStr) -> std::io::Result<()> {
        let mut out = BufWriter::new(std::fs::File::create_new(path)?);
        self.csv(&mut out)?;
        out.flush()
    }

    fn csv(&self, out: &mut impl Write) -> std::io::Result<()> {
        writeln!(out, "sequence,elapsed_us,{}_us", LABELS.join("_us,"))?;
        for row in &self.rows {
            write!(out, "{},{}", row.sequence, row.elapsed)?;
            for us in row.us {
                write!(out, ",{us}")?;
            }
            writeln!(out)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn record(profile: &mut Profile, sequence: u64, start: Instant) {
        let at = |offset| start + Duration::from_micros(offset);
        let submission = Submission {
            frame: FrameTiming {
                sequence,
                sampled: start,
                published: at(1),
            },
            start: at(3),
            drawn: at(6),
            queued: at(10),
        };
        let blit = Blit {
            acquired: at(15),
            copied: at(21),
            flushed: at(28),
            submitted: at(36),
            ready: at(45),
        };
        profile.record(submission, blit, at(55));
    }

    #[test]
    fn trace_preserves_stage_boundaries_and_does_not_time_across_menus() {
        let mut profile = Profile::default();
        let start = Instant::now();
        record(&mut profile, 3, start);
        record(&mut profile, 5, start + Duration::from_micros(100));
        profile.break_interval();
        record(&mut profile, 6, start + Duration::from_micros(500));
        let mut out = Vec::new();
        profile.csv(&mut out).unwrap();
        let csv = String::from_utf8(out).unwrap();
        let mut lines = csv.lines();
        assert_eq!(lines.next().unwrap().split(',').count(), 17);
        assert_eq!(lines.next(), Some("3,55,1,2,3,4,5,6,7,8,9,10,52,55,0,0,0"));
        assert_eq!(
            lines.next(),
            Some("5,155,1,2,3,4,5,6,7,8,9,10,52,55,100,100,100")
        );
        assert_eq!(lines.next(), Some("6,555,1,2,3,4,5,6,7,8,9,10,52,55,0,0,0"));
    }

    #[test]
    fn occupied_trace_destination_does_not_fail_playback_or_overwrite_data() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("existing.csv");
        std::fs::write(&file, "earlier trial").unwrap();
        let mut profile = Profile::default();
        record(&mut profile, 1, Instant::now());
        profile.report(Some(file.as_os_str()));
        assert_eq!(std::fs::read_to_string(file).unwrap(), "earlier trial");
    }

    #[test]
    fn trace_reports_overflow_without_overwriting_earlier_frames() {
        let mut profile = Profile::default();
        let now = Instant::now();
        for sequence in 1..=LIMIT + 2 {
            record(&mut profile, sequence as u64, now);
        }
        assert_eq!(profile.omitted, 2);
        assert_eq!(profile.rows.last().unwrap().sequence, LIMIT as u64);
    }
}
