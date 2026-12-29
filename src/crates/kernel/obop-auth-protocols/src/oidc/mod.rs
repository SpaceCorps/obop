//! OpenID Connect token checks and the test identity provider.

pub mod google;
#[cfg(test)]
mod google_tests;
pub mod hosted;
#[cfg(any(test, feature = "test-support"))]
pub mod soft;
pub mod verify;
#[cfg(test)]
mod verify_tests;
