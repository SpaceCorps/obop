//! OpenID Connect token checks and the test identity provider.

#[cfg(any(test, feature = "test-support"))]
pub mod soft;
pub mod verify;
#[cfg(test)]
mod verify_tests;
