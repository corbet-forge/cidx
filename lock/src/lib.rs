//! Locks single folders and files inside a Git repository, each with a key of its own. See README.md.

pub mod git;
pub mod helper;
pub mod keys;
pub mod lfs;
pub mod seal;
pub mod store;
pub mod sync;
pub mod unit;
