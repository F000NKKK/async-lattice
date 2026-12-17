//! Platform-independent readiness contracts and retry helpers.
#![forbid(unsafe_code)]
#![warn(missing_docs)]

pub mod capability;
pub mod readiness;
pub use capability::{Capability, CapabilityProvider, DescribedSet};
