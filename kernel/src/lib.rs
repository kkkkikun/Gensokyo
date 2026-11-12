#![no_std]

//! Platform-independent boot-memory description and physical-frame bookkeeping.
//! The library can also be tested on the host without executing privileged code.

#[cfg(test)]
extern crate std;

pub mod boot;
pub mod mm;
