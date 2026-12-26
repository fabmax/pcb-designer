//! The tests' scripted agent as a program: set it as an agent's command (Settings →
//! Agents) to try the chat panel without a model. See `tests/all/fake.rs` for what it
//! answers to.

#[allow(dead_code)]
#[path = "../tests/all/fake.rs"]
mod fake;

use agent_client_protocol::{ConnectTo, Stdio};

fn main() {
    if let Err(e) = futures::executor::block_on(fake::Fake::default().connect_to(Stdio::new())) {
        eprintln!("{e}");
        std::process::exit(1);
    }
}
