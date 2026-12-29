use crate::{FRAME_BYTES, Header, Track, container::Decoder, invalid};
use retroflux_worker::{Mode, Worker};
use std::collections::VecDeque;
use std::fs::File;
use std::io::{self, Read, Seek};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

struct Hunk {
    index: u32,
    bytes: Vec<u8>,
    result: Option<io::Result<()>>,
}

struct Ahead {
    jobs: Worker<Hunk>,
    cancel: Arc<AtomicBool>,
    ready: VecDeque<Hunk>,
    spare: Vec<Vec<u8>>,
    /// First index not yet queued. Outstanding jobs always form a contiguous run.
    next: u32,
    depth: u32,
    running: bool,
}

impl Ahead {
    fn schedule(&mut self, end: u32, bytes: usize) -> io::Result<()> {
        while self.next < end {
            let hunk = Hunk {
                index: self.next,
                bytes: self.spare.pop().unwrap_or_else(|| vec![0; bytes]),
                result: None,
            };
            self.jobs.submit(hunk).map_err(io::Error::other)?;
            self.next += 1;
        }
        Ok(())
    }

    fn prefetch(&mut self, index: u32, header: &Header) -> io::Result<()> {
        if self.running && self.jobs.threaded() {
            self.schedule(
                (index + self.depth + 1).min(header.hunks),
                header.hunk_bytes as usize,
            )?;
        }
        Ok(())
    }

    fn settle(&mut self) -> io::Result<()> {
        self.cancel.store(true, Ordering::Relaxed);
        let result = self.jobs.rest(|job| {
            if job.result.is_some() {
                self.ready.push_back(job);
            } else {
                self.spare.push(job.bytes);
            }
        });
        self.cancel.store(false, Ordering::Relaxed);
        if let Some(last) = self.ready.back() {
            self.next = last.index + 1;
        }
        result.map_err(io::Error::other)
    }

    fn load(&mut self, index: u32, buffer: &mut Vec<u8>) -> io::Result<()> {
        let first = self.next - (self.ready.len() + self.jobs.pending()) as u32;
        if !(first..self.next).contains(&index) {
            self.settle()?;
            self.spare.extend(self.ready.drain(..).map(|job| job.bytes));
            self.next = index;
            self.schedule(index + 1, buffer.len())?;
        }
        loop {
            let mut job = if let Some(job) = self.ready.pop_front() {
                job
            } else {
                self.jobs.receive().map_err(io::Error::other)?
            };
            if job.index == index {
                let result = job.result.expect("cancelled jobs reclaimed by settle");
                if result.is_ok() {
                    std::mem::swap(buffer, &mut job.bytes);
                }
                self.spare.push(job.bytes);
                return result;
            }
            // An unused speculative failure is not a guest read error.
            self.spare.push(job.bytes);
        }
    }
}

impl Drop for Ahead {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

enum Source<R: Read + Seek> {
    Local(Option<Box<Decoder<R>>>),
    Ahead(Ahead),
}

/// A single-owner CHD decoder and hunk cache. Use a mutex when sharing a
/// drive between machines. The default synchronous path accepts borrowed input.
pub struct Chd<R: Read + Seek = File> {
    header: Header,
    tracks: Vec<Track>,
    source: Source<R>,
    current: Option<u32>,
    data: Vec<u8>,
    fills: u64,
}

impl Chd<File> {
    pub fn open(path: impl AsRef<Path>) -> io::Result<Self> {
        Self::from_reader(File::open(path)?)
    }
}

impl<R: Read + Seek> Chd<R> {
    /// Open a standalone image. Map extents and references are checked here;
    /// hunk checksums are verified lazily on first decode.
    pub fn from_reader(reader: R) -> io::Result<Self> {
        let (decoder, header, tracks) = Decoder::open(reader)?;
        Ok(Self {
            data: vec![0; header.hunk_bytes as usize],
            header,
            tracks,
            source: Source::Local(Some(Box::new(decoder))),
            current: None,
            fills: 0,
        })
    }
    pub fn header(&self) -> &Header {
        &self.header
    }
    pub fn tracks(&self) -> &[Track] {
        &self.tracks
    }
    /// Successful demand cache fills (not speculative work), for profiling.
    pub fn fills(&self) -> u64 {
        self.fills
    }

    /// Opt into up to 32 hunks of lookahead. A zero depth pauses prefetch.
    /// Without a spare CPU or on spawn failure only demanded hunks are decoded.
    pub fn read_ahead(&mut self, depth: u32) -> io::Result<()>
    where
        R: Send + 'static,
    {
        if depth > 32 {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        if depth == 0 {
            return self.rest();
        }
        if let Source::Local(local) = &mut self.source {
            // Move the decoder once. The action owns the stream and codec
            // scratch for the lifetime of the thread (or inline fallback).
            let cancel = Arc::new(AtomicBool::new(false));
            let stop = cancel.clone();
            let header = self.header.clone();
            let mut decoder = local.take().unwrap();
            let jobs = Worker::new("disc", Mode::Auto, move |job: &mut Hunk| {
                if !stop.load(Ordering::Relaxed) {
                    job.result = Some(decoder.decode(job.index, &header, &mut job.bytes));
                }
            });
            self.source = Source::Ahead(Ahead {
                jobs,
                cancel,
                ready: VecDeque::new(),
                spare: Vec::new(),
                next: 0,
                depth,
                running: false,
            });
        }
        if let Source::Ahead(ahead) = &mut self.source {
            ahead.depth = depth;
        }
        self.resume()
    }

    /// Cancel queued speculation and wait for at most one active decode. Keeps
    /// completed hunks for the next call; errors surface only on demand.
    pub fn rest(&mut self) -> io::Result<()> {
        if let Source::Ahead(ahead) = &mut self.source {
            ahead.running = false;
            ahead.settle()?;
        }
        Ok(())
    }

    /// Resume configured lookahead (for example at field start).
    pub fn resume(&mut self) -> io::Result<()> {
        if let Source::Ahead(ahead) = &mut self.source {
            ahead.running = true;
            if let Some(index) = self.current {
                if ahead.ready.is_empty() && ahead.jobs.pending() == 0 {
                    ahead.next = index + 1;
                }
                ahead.prefetch(index, &self.header)?;
            }
        }
        Ok(())
    }

    /// Take time waiting on a background decoder since the previous call.
    pub fn take_wait(&mut self) -> Duration {
        match &mut self.source {
            Source::Local(_) => Duration::ZERO,
            Source::Ahead(ahead) => ahead.jobs.take_wait(),
        }
    }

    /// Read one physical frame, including subcode. No gap synthesis, byte
    /// swapping, sector conversion or timing policy is applied.
    pub fn frame(&mut self, frame: u32) -> io::Result<&[u8; FRAME_BYTES]> {
        if frame >= self.header.frames {
            return Err(invalid("frame outside CHD"));
        }
        let per_hunk = self.header.hunk_bytes / FRAME_BYTES as u32;
        let index = frame / per_hunk;
        if self.current != Some(index) {
            self.current = None;
            match &mut self.source {
                Source::Local(decoder) => {
                    decoder
                        .as_mut()
                        .unwrap()
                        .decode(index, &self.header, &mut self.data)?
                }
                Source::Ahead(ahead) => {
                    ahead.load(index, &mut self.data)?;
                    ahead.prefetch(index, &self.header)?;
                }
            }
            self.current = Some(index);
            self.fills += 1;
        }
        let at = (frame % per_hunk) as usize * FRAME_BYTES;
        Ok(self.data[at..at + FRAME_BYTES].try_into().unwrap())
    }
}
