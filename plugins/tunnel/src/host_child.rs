//! The host's `Child` as a `TunnelProcess`.

use crate::supervisor::TunnelProcess;
use openidea_plugin::Error;
use openidea_plugin::host::{Child, Chunk};

/// The most output one poll reads.
const POLL_BYTES: u32 = 1 << 20;

pub struct HostChild(pub Child);

impl TunnelProcess for HostChild {
    fn poll(&mut self) -> Result<Chunk, Error> {
        self.0.poll(POLL_BYTES)
    }

    fn kill(&mut self) {
        let _ = self.0.kill();
    }
}
