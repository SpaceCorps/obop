//! Package sources, catalogue validation and dependency resolution.

use obop_pkg_manifest::{manifest, migrate, semver};

pub mod check;
pub mod files;
pub mod marketplace;
pub mod resolve;
