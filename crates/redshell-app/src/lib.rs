//! The parts of RedShell that run without a window: the SSH askpass broker
//! and the keychain (reachable from integration tests).

pub mod askpass;
pub mod secrets;
