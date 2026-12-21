//! Declarative package schema, validation, compatibility and data migrations.

pub mod describe;
pub mod manifest;
pub mod migrate;
pub mod semver;
pub mod spdx;

pub use manifest::Manifest;
