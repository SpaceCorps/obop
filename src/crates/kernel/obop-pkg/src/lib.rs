//! Declarative module packages: the `obop.toml` format, runtime install and removal, the
//! marketplace, and the admin commands that drive them.

pub mod accounts;
pub mod brand;
pub use obop_pkg_catalog::{check, files, marketplace, resolve};
pub use obop_pkg_manifest::{describe, manifest, migrate, semver, spdx};
pub mod devices;
mod extensions;
pub mod installer;
mod route_owner;
pub mod service_accounts;
mod sso;
pub use sso::{grant_rows, grants_csv};
mod sync;
pub mod views;

pub use accounts::register_accounts;
pub use check::{Report, check_manifest, check_package};
pub use devices::register_devices;
pub use installer::{
    CoreCompat, GateReceipt, GateRequest, Installer, MigrationGate, NotLoaded, PackageInfo,
    RollbackInfo, UpdateAll, UpdateInfo, admin_module, register_admin,
};
pub use manifest::Manifest;
pub use marketplace::{Bundled, Chain, Http, Listing, Marketplace};
pub use service_accounts::{register_service_accounts, service_principal};
#[cfg(test)]
mod dependency_tests;
#[cfg(test)]
mod guard_tests;
#[cfg(test)]
mod index_tests;
#[cfg(test)]
mod ledger_tests;
#[cfg(test)]
mod limits_tests;
#[cfg(test)]
mod model_rules_tests;
#[cfg(test)]
mod public_tests;
#[cfg(test)]
mod ui_tests;
#[cfg(test)]
mod update_tests;
