//! Principals for the local development server and CLI.

use obop_commands::{Authenticator, Dispatcher, Principal};
use obop_pkg::Installer;
use std::sync::Arc;

/// The fixed groups that every stock dev-admin and dev-agent hold: covers the built-in modules.
const DEV_GROUPS: &[&str] = &[
    "base.user",
    "privacy.officer",
    "product.user",
    "product.manager",
    "product.cost_viewer",
    "crm.user",
    "crm.manager",
    "sales.user",
    "sales.manager",
    "invoicing.user",
    "invoicing.manager",
    "connectors.user",
    "connectors.admin",
    "jobs.admin",
    "observability.user",
    "observability.manager",
    "mileage.driver",
    "mileage.reviewer",
    "mileage.admin",
    "api.import_map_read",
];

/// The groups of `dev-admin` and `dev-agent`: the fixed built-in groups plus the own-namespace
/// groups of installed packages and customer modules, read from the dispatcher at call time.
/// A group is in a module's own namespace when it starts with `{module_id}.`, so a group of
/// another module that such a module uses (`platform.admin`, for example) is not granted.
/// Nor is the write group of a read-only model (D103): only the account that holds it by name
/// writes there.
fn dev_groups(dispatcher: &Dispatcher, modules: &[String]) -> Vec<String> {
    let mut g: Vec<String> = DEV_GROUPS.iter().map(|s| s.to_string()).collect();
    if modules.is_empty() {
        return g;
    }
    let mut extra = std::collections::BTreeSet::new();
    for name in dispatcher.model_names() {
        let Some(owner) = dispatcher.model_owner(&name) else {
            continue;
        };
        if !modules.contains(&owner) {
            continue;
        }
        let Some(d) = dispatcher.model_def(&name) else {
            continue;
        };
        let own = format!("{owner}.");
        let held_by_name = d.ext.read_only.then_some(d.write_group);
        extra.extend(
            [d.read_group, d.write_group]
                .into_iter()
                .chain(d.fields.iter().map(|f| f.permission_group))
                .chain(d.commands.iter().map(|c| c.permission_group))
                .chain(d.access.iter().flat_map(|a| a.see_all.iter().copied()))
                .filter(|x| x.starts_with(&own) && Some(*x) != held_by_name)
                .map(String::from),
        );
    }
    for x in extra {
        if !g.contains(&x) {
            g.push(x);
        }
    }
    g
}

/// `--dev-auth`: the development principals, selected by bearer token. Test values only: the
/// server binds to localhost and real authentication (D33) replaces this before any non-local
/// use. Loopback only.
/// `dev-admin` and `dev-agent` hold [`dev_groups`], read from the registry at every `resolve`,
/// so a package installed through the REST or MCP surface while the server runs is picked up
/// immediately. A CLI install in another process still needs a restart. `dev-sales` keeps a
/// fixed list (tests rely on its limited groups).
pub struct DevAuth {
    /// The registry and the installer the package groups are read from; `None` holds the fixed
    /// groups only.
    registry: Option<(Arc<Dispatcher>, Arc<Installer>)>,
    /// The ids of the build's modules of origin customer (D98), fixed at start.
    customer: Vec<String>,
}

impl DevAuth {
    pub fn new(
        dispatcher: &Arc<Dispatcher>,
        installer: &Arc<Installer>,
        modules: &[obop_registry::Module],
    ) -> Self {
        Self {
            registry: Some((Arc::clone(dispatcher), Arc::clone(installer))),
            customer: modules
                .iter()
                .filter(|m| m.meta.origin == obop_registry::Origin::Customer)
                .map(|m| m.id.clone())
                .collect(),
        }
    }

    /// A `DevAuth` with only the fixed built-in groups: for tests that build a bare
    /// `Dispatcher` without installing packages.
    #[cfg(feature = "test-support")]
    pub fn stock() -> Self {
        Self {
            registry: None,
            customer: Vec::new(),
        }
    }

    fn groups(&self) -> Vec<String> {
        match &self.registry {
            None => DEV_GROUPS.iter().map(|s| s.to_string()).collect(),
            Some((dispatcher, installer)) => {
                let mut modules = installer.package_ids();
                modules.extend(self.customer.iter().cloned());
                dev_groups(dispatcher, &modules)
            }
        }
    }
}

impl Authenticator for DevAuth {
    fn resolve(&self, token: &str) -> Option<Principal> {
        match token {
            "dev-admin" | "dev-agent" => {
                let g = self.groups();
                let refs: Vec<&str> = g.iter().map(|s| s.as_str()).collect();
                Some(if token == "dev-admin" {
                    Principal::user(token, &refs)
                } else {
                    Principal::agent(token, &refs, &refs)
                })
            }
            "dev-sales" => Some(Principal::user(
                "dev-sales",
                &[
                    "base.user",
                    "crm.user",
                    "sales.user",
                    "product.user",
                    "connectors.user",
                ],
            )),
            _ => None,
        }
    }
    fn login(&self, _: &str, _: &str) -> Result<String, String> {
        Err("login is disabled with --dev-auth; use a dev token".into())
    }
    fn issue_agent_token(&self, _: &Principal, _: &[String], _: &str) -> Result<String, String> {
        Err("agent tokens are disabled with --dev-auth".into())
    }
}
