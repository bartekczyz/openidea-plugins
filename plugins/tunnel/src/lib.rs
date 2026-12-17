//! Tunnel: shares a local port with a public link through a tunnel CLI.

pub mod cloudflare;
pub mod failure;
pub mod messages;
pub mod provider;
pub mod supervisor;
pub mod target;
pub mod timer;
pub mod tunnel;

use openidea_plugin::{Error, Invocation, Plugin, register_plugin};

#[derive(Default)]
pub struct TunnelPlugin;

impl Plugin for TunnelPlugin {
    fn run_command(&mut self, id: &str, _ctx: &Invocation, _arg: Option<&str>) -> Result<Option<String>, Error> {
        Err(format!("unknown command {id}").into())
    }
}

register_plugin!(TunnelPlugin);
