//! `po-remote` - projects on other machines.
//!
//! A remote folder is named by an address read in Auto mode ([`address`]), the user's
//! `~/.ssh/config` filling what it leaves out ([`ssh_config`]). Over SSH, the session's tools
//! work there through one connection ([`ssh`]); the machine's key is checked, its password kept
//! in the Windows Credential Manager ([`secrets`]). [`probe`] tells what a machine offers.

pub mod address;
pub mod certs;
pub mod identities;
pub mod keys;
pub mod mirror;
pub mod probe;
pub mod secrets;
pub mod ssh;
pub mod ssh_config;

pub use address::{Protocol, Spec, parse};
pub use ssh::{Access, ConnectError, open_project};
