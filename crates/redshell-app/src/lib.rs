//! The parts of RedShell that run without a window: the SSH askpass broker,
//! how its questions are routed to windows, and the keychain (reachable
//! from integration tests).

pub mod askpass;
pub mod prompt_queue;
pub mod secrets;
