// SPDX-License-Identifier: GPL-3.0-only
//! Core logic of ZFS Toolbox, independent from the user interface.
//!
//! This crate talks to OpenZFS only through its command-line tools
//! (`zfs` and `zpool`), using their script-friendly output (`-H -p`).
//! It never links against `libzfs`, whose ABI changes between releases.
//!
//! Everything here is pure and unit-tested: command builders, output
//! parsers, name validation and the protocol spoken with the privileged
//! helper. Running the commands is delegated to a [`runner::Runner`].

pub mod access;
pub mod alerts;
pub mod automation;
pub mod command;
pub mod dataset;
pub mod declarative;
pub mod error;
pub mod helper;
pub mod inventory;
pub mod metrics;
pub mod monitoring;
pub mod names;
pub mod ops;
pub mod pool;
pub mod properties;
pub mod propinfo;
pub mod runner;
pub mod sendrecv;
pub mod server;
pub mod session;
pub mod snapshot;
pub mod space;
pub mod status;
pub mod transfer;
pub mod tunables;
pub mod units;
pub mod version;

pub use error::{Error, Result};
