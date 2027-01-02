//! Count HTTP bytes after TLS but before ureq removes framing and decodes gzip.
//! Keep the unversioned ureq transport hooks out of normal metadata builds.
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering::Relaxed},
};

use ureq::unversioned::resolver::DefaultResolver;
use ureq::unversioned::transport::{
    Buffers, ConnectionDetails, Connector, DefaultConnector, NextTimeout, Transport,
};
use ureq::{Agent, Error, config::Config};

#[derive(Clone, Debug, Default)]
pub(super) struct Meter {
    connections: Arc<AtomicUsize>,
    received: Arc<AtomicUsize>,
}

impl Meter {
    pub fn agent(&self, config: Config) -> Agent {
        Agent::with_parts(
            config,
            DefaultConnector::default().chain(self.clone()),
            DefaultResolver::default(),
        )
    }

    pub fn take(&self) -> (usize, usize) {
        (
            self.connections.swap(0, Relaxed),
            self.received.swap(0, Relaxed),
        )
    }
}

impl Connector<Box<dyn Transport>> for Meter {
    type Out = Measured;

    fn connect(
        &self,
        _: &ConnectionDetails,
        inner: Option<Box<dyn Transport>>,
    ) -> Result<Option<Measured>, Error> {
        Ok(inner.map(|inner| {
            self.connections.fetch_add(1, Relaxed);
            Measured {
                inner,
                received: self.received.clone(),
            }
        }))
    }
}

#[derive(Debug)]
pub(super) struct Measured {
    inner: Box<dyn Transport>,
    received: Arc<AtomicUsize>,
}

impl Transport for Measured {
    fn buffers(&mut self) -> &mut dyn Buffers {
        self.inner.buffers()
    }

    fn transmit_output(&mut self, amount: usize, timeout: NextTimeout) -> Result<(), Error> {
        self.inner.transmit_output(amount, timeout)
    }

    fn await_input(&mut self, timeout: NextTimeout) -> Result<bool, Error> {
        let before = self.buffers().input().len();
        let progress = self.inner.await_input(timeout)?;
        let appended = self.buffers().input().len() - before;
        self.received.fetch_add(appended, Relaxed);
        Ok(progress)
    }

    fn is_open(&mut self) -> bool {
        self.inner.is_open()
    }

    fn is_tls(&self) -> bool {
        self.inner.is_tls()
    }
}
