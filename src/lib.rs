#![cfg_attr(not(any(test, feature = "control")), no_std)]

pub mod color;
pub mod openvr;
pub mod reactor;
pub mod schedule;

#[cfg(feature = "control")]
pub mod cli;
#[cfg(feature = "control")]
pub mod daemon;
#[cfg(feature = "control")]
pub mod ipc;
#[cfg(feature = "control")]
pub mod manifest;
#[cfg(feature = "control")]
pub mod tray;
