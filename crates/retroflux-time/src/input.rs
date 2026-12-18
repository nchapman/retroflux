/// Repeatable test bytes, not cryptographic randomness. SplitMix64 words are
/// emitted least significant byte first, independent of host and chunk size.
#[derive(Clone, Debug)]
pub struct SeededBytes {
    state: u64,
    word: u64,
    remaining: u8,
}

impl SeededBytes {
    pub fn new(seed: u64) -> Self {
        Self {
            state: seed,
            word: 0,
            remaining: 0,
        }
    }

    pub fn fill(&mut self, output: &mut [u8]) {
        for byte in output {
            if self.remaining == 0 {
                self.state = self.state.wrapping_add(0x9e3779b97f4a7c15);
                let mut z = self.state;
                z = (z ^ (z >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
                z = (z ^ (z >> 27)).wrapping_mul(0x94d049bb133111eb);
                self.word = z ^ (z >> 31);
                self.remaining = 8;
            }
            *byte = self.word as u8;
            self.word >>= 8;
            self.remaining -= 1;
        }
    }
}

/// All positions are zero-based indices into the recording.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ReplayError {
    #[error("unexpected request after {index} samples")]
    Exhausted { index: usize },
    #[error("request differs from recording at sample {index}")]
    Mismatch { index: usize },
    #[error("missing requests for {remaining} samples starting at {index}")]
    Unused { index: usize, remaining: usize },
}

/// Strict, ordered replay of caller-defined (request, response) pairs.
/// Include the tick and channel in the request if timing and ordering both matter.
#[derive(Debug)]
#[must_use = "call finish to check for missing requests"]
pub struct Replay<'a, K, V> {
    samples: &'a [(K, V)],
    position: Result<usize, ReplayError>,
}

impl<'a, K: Eq, V> Replay<'a, K, V> {
    pub fn new(samples: &'a [(K, V)]) -> Self {
        Self {
            samples,
            position: Ok(0),
        }
    }

    /// Return the next value only on an exact match. The first error is sticky.
    pub fn read(&mut self, request: &K) -> Result<&'a V, ReplayError> {
        let index = self.position?;
        let error = match self.samples.get(index) {
            Some((expected, value)) if expected == request => {
                self.position = Ok(index + 1);
                return Ok(value);
            }
            Some(_) => ReplayError::Mismatch { index },
            None => ReplayError::Exhausted { index },
        };
        self.position = Err(error);
        Err(error)
    }

    /// Require exactly as many successful reads as there were recorded samples.
    pub fn finish(self) -> Result<(), ReplayError> {
        let index = self.position?;
        let remaining = self.samples.len() - index;
        if remaining != 0 {
            return Err(ReplayError::Unused { index, remaining });
        }
        Ok(())
    }
}
