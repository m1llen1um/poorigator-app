//! The devices the daemon owns. Each runs on its own threads and only sends `Msg`s to the core.

pub mod m575;
pub mod voyager;
