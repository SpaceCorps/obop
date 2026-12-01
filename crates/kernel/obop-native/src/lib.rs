//! The native module API (D98, C2): what a customer's crate implements to put its own module into
//! its own build of obop, and the context it is handed. A customer build is a Rust workspace that
//! depends on obop's crates at one exact commit, lists its modules in an `obop::Build` and calls
//! `obop::run`. The stock binary lists none.
//!
//! The native API is this crate (the trait, [`Ctx`] and [`NATIVE_API_VERSION`]) together with the
//! types that a module's code has to name to implement the trait, and [`NATIVE_API_VERSION`]
//! counts its breaking changes. Those types are, from `obop_registry`, `Module`, `ModuleMeta`
//! (made by `ModuleMeta::customer` and its builder methods, never by a struct literal), `ModelDef`,
//! `FieldDef` and `CommandDef`, and from `obop_commands`, `Value`, `Dispatcher` (`register_crud`
//! and `register`) and `Store`. A build also names the types it hands to `obop::Build::route_tree`
//! and `obop::Build::provider` (D102, D101): from `obop_http`, `RouteTree`, `Route`, `KeyReader`,
//! `Upstream` and `Owner` with the types their builder methods take, and from `obop_connectors`,
//! `Provider` (made by `Provider::native`) and `SessionPurpose`; these are in the native API too
//! (Q211). Everything else in obop's crates is internal and may change without a bump, even where
//! Rust lets a customer crate name it.
//!
//! Only this crate's own three exports are pinned by a test (`tests/surface.rs`). For the types of
//! the other two crates the bump is a matter of review until a test compiles a customer crate
//! against them (the fixture of C4); a change to them that breaks such a crate bumps the number.
//!
//! A native module is trusted code. It runs in the same process as the rest of obop, with the
//! same access to every record and every sealed secret of its own instance, and it is not
//! sandboxed (D98, Threat model).

use obop_commands::{Dispatcher, Store};
use obop_connectors::Runtime as Connectors;
use obop_registry::Module;
use std::sync::Arc;

/// The version of this API: an integer that counts its breaking changes (D98 Decision 6). A
/// module states the number it was written for ([`NativeModule::native_api`]) and the build
/// refuses to start with a module that states another one, so that moving the pin of obop to a
/// commit with a changed API stops at the line that says so and not in the middle of a request.
pub use obop_types::NATIVE_API_VERSION;

/// A module written in Rust and compiled into a customer's build of obop.
///
/// It declares itself in the same terms as a built-in module: a [`Module`] with its models and
/// their commands, and its metadata (`ModuleMeta::customer`, which carries the customer's author
/// and licence and the origin "customer"). Binding the handlers of those commands is `register`,
/// as it is for a built-in module. The surfaces (the command line, REST, MCP, OpenAPI, the
/// metadata of the back office) are generated from the registry as for every module, so a module
/// has all of them or none.
pub trait NativeModule: Send + Sync + 'static {
    /// The [`NATIVE_API_VERSION`] this module was written against. Write
    /// `obop_native::NATIVE_API_VERSION` when the module has been checked against the API of the
    /// pinned commit, and a number only to hold a module back on purpose.
    fn native_api(&self) -> u32;

    /// The module's id, models, commands and metadata. It is called more than once and must
    /// return the same module each time. The id is the module's namespace: lowercase letters,
    /// digits and underscores, starting with a letter, at most 40 characters, and not the id of
    /// any module that is already registered. A model of the module must not have the name of a
    /// model that is already registered.
    fn module(&self) -> Module;

    /// Bind the handlers and guards of the module: normally `ctx.dispatcher.register_crud` for the
    /// models that have the generated commands, then the handlers of the custom commands. It
    /// runs once per app, after the built-in modules and before the installer of packages, so
    /// that the clash and dependency checks of packages cover this module. Every model that
    /// `module()` declares must be registered here; a build refuses a module that leaves one out.
    fn register(&self, ctx: &Ctx);

    /// Fake demo records, written with the demo data of the built-in modules and under the same
    /// rule: only into an instance that holds no parties yet. Does nothing by default.
    fn seed_demo(&self, _ctx: &Ctx) {}
}

/// What a native module is handed to register itself and to seed demo data. New members are added
/// as the API grows (the type is `#[non_exhaustive]`, so a customer crate reads fields and never
/// builds one except through [`Ctx::new`]).
///
/// A handler that is registered on `dispatcher` must not keep an `Arc` of it: the dispatcher holds
/// the handler, so that is a cycle and the instance is never released. Keep a `Weak` (the
/// connectors runtime does).
#[non_exhaustive]
pub struct Ctx {
    pub dispatcher: Arc<Dispatcher>,
    pub store: Store,
    /// The connectors runtime (D54): the egress policy, sealed connections, webhooks.
    pub connectors: Arc<Connectors>,
}

impl Ctx {
    /// For obop's own app and its test kit. A customer module is handed a `Ctx` and does not
    /// make one.
    pub fn new(dispatcher: Arc<Dispatcher>, store: Store, connectors: Arc<Connectors>) -> Self {
        Self {
            dispatcher,
            store,
            connectors,
        }
    }
}
