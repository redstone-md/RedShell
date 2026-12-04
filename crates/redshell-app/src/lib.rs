//! The parts of RedShell that run without a window: the SSH askpass broker,
//! how its questions are routed to windows, the keychain, and the clients
//! of RedShell servers (reachable from integration tests).

pub mod askpass;
pub mod prompt_queue;
pub mod remote;
pub mod secrets;
