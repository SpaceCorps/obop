//! Making an instance real. The control plane only knows this trait.

use std::sync::Mutex;

/// The AI settings an instance is started with (D110): the proxy's address, the instance's own
/// key and what the plan allows. Handed over as environment variables only; the key is a secret
/// one and appears in no record, log or `Debug` output.
#[derive(Clone)]
pub struct AiEnv {
    pub base_url: String,
    pub key: String,
    pub model: String,
    pub models: Vec<String>,
    pub plan: String,
    /// 0 to 3, see `plans::parse_autonomy`.
    pub autonomy: u8,
}

impl std::fmt::Debug for AiEnv {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "AiEnv {{ plan: {:?}, key: .. }}", self.plan)
    }
}

/// The environment variable names the control plane's own settings use: a tenant must never
/// inherit them.
pub const CONTROL_ONLY_ENV: [&str; 16] = [
    "OBOP_PLATFORM_ALERT_URL",
    "OBOP_LLMPROXY_MASTER_KEY",
    "OBOP_LLMPROXY_URL",
    "OBOP_STRIPE_SECRET_KEY",
    "OBOP_STRIPE_WEBHOOK_SECRET",
    "OBOP_STRIPE_PRICE_SOLO",
    "OBOP_STRIPE_PRICE_TEAM",
    "OBOP_STRIPE_PRICE_BUSINESS",
    "OBOP_STRIPE_API_BASE",
    "OBOP_STRIPE_TEST_FUNDS",
    "OBOP_HOSTED_OWNER_LOGIN",
    "OBOP_MICROSOFT_CLIENT_ID",
    "OBOP_MICROSOFT_CLIENT_SECRET",
    "OBOP_GOOGLE_CLIENT_ID",
    "OBOP_GOOGLE_CLIENT_SECRET",
    "OBOP_GOOGLE_TEST_BASE",
];

/// One environment variable of an instance: `(name, value, secret)`.
pub type Var = (&'static str, String, bool);

impl AiEnv {
    /// `(name, value, secret)` for each variable.
    pub fn vars(&self) -> Vec<Var> {
        vec![
            ("OBOP_AI_BASE_URL", self.base_url.clone(), false),
            ("OBOP_AI_KEY", self.key.clone(), true),
            ("OBOP_AI_MODEL", self.model.clone(), false),
            ("OBOP_AI_MODELS", self.models.join(","), false),
            ("OBOP_AI_PLAN", self.plan.clone(), false),
            ("OBOP_AI_AUTONOMY", self.autonomy.to_string(), false),
        ]
    }
}

/// Plain settings, as `(name, value)`, that follow from the state of an instance's record and not
/// from a choice of the operator (`trial::state_env`, D117). An instance gets them when it is made
/// and again with every later change of its settings, so that they follow the state.
pub type StateEnv = Vec<(&'static str, String)>;

#[derive(Debug, Clone)]
pub struct InstanceSpec {
    /// Public key for dashboard launches by the original owner. No provider secrets.
    pub launch_key: Option<String>,
    /// The id of the instance's record. What a provisioner makes in a place it shares with others
    /// is marked with it, so that only that is ever taken away again.
    pub id: String,
    pub slug: String,
    pub owner_email: String,
    /// First admin's Argon2id hash. For hosted-only sign-in the secret is discarded.
    pub password_hash: String,
    /// The instance's update token (D63): lets it ask this control plane to upgrade it, and
    /// nothing else. Handed over once, as a secret environment variable; the control plane
    /// keeps only its hash.
    pub update_token: String,
    /// Where the instance reaches the control plane (`OBOP_UPDATE_URL`); empty when unknown.
    pub control_url: String,
    /// The instance's AI key and plan (D110); `None` when the control plane has no llmproxy.
    pub ai: Option<AiEnv>,
    pub state_env: StateEnv,
}

#[derive(Debug, Clone)]
pub struct Provisioned {
    /// Whatever the provisioner needs to find the instance again (a service id, a port).
    pub external_id: String,
    pub url: String,
}

/// A service that exists at the provider and is named like that of an instance.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Service {
    /// The provider's own id, the `external_id` of the instance it belongs to.
    pub id: String,
    /// The slug in its name.
    pub slug: String,
}

/// Reports what a long-running step is doing right now; shown live to the person waiting.
pub type Progress<'a> = &'a (dyn Fn(&str) + Sync);

/// Told the provider's own id of the service a `create` has made, the moment there is one (see
/// `Provisioner::create_noting`).
pub type OnService<'a> = &'a (dyn Fn(&str) + Sync);

pub trait Provisioner: Send + Sync {
    fn create(&self, spec: &InstanceSpec, progress: Progress) -> Result<Provisioned, String>;
    /// `create`, which also tells `on_service` the provider's id of the service it has made, as
    /// soon as it has one and before the wait for the service to come up (on Sliplane that wait
    /// is minutes long). The control plane writes the id on the instance's record at once, so a
    /// stop in the middle of the wait leaves it where the clean-up of the next attempt finds it:
    /// `delete` takes it as `external_id`, and the retry never meets a service nobody knows
    /// about. This is what the control plane calls. The default tells nothing, which is right for
    /// a provisioner with no such moment; one that overrides this gives its `create` the body
    /// `self.create_noting(spec, progress, &|_| {})`.
    fn create_noting(
        &self,
        spec: &InstanceSpec,
        progress: Progress,
        _on_service: OnService,
    ) -> Result<Provisioned, String> {
        self.create(spec, progress)
    }
    /// Whether something that has no record here holds the name already, where the instances
    /// live. Asked before a record is made, so the person can choose another name; a set-up that
    /// meets such a name fails, and leaves what holds it alone.
    fn name_taken(&self, _slug: &str) -> Result<bool, String> {
        Ok(false)
    }
    /// Whether this provisioner can say which services exist (`services`).
    fn lists_services(&self) -> bool {
        false
    }
    /// The services that exist where the instances live and are named like an instance, whoever
    /// made them. They are compared with the records, and only reported (see `strays`).
    fn services(&self) -> Result<Vec<Service>, String> {
        Err("this provisioner has no list of services".into())
    }
    /// Remove what was made for the instance `id` (its record), and nothing else: a failed set-up
    /// is cleaned up with this, and its name can be that of something it did not make.
    /// `external_id` is empty when no service was made for it.
    fn delete(
        &self,
        id: &str,
        slug: &str,
        external_id: &str,
        progress: Progress,
    ) -> Result<(), String>;
    /// The image new instances start from, when the provisioner runs images (recorded with each
    /// instance, so an upgrade knows what it replaces).
    fn image(&self) -> Option<String> {
        None
    }
    /// Where an instance of this provisioner serves its back office, after its address. An
    /// instance started from the image has its public site at `/` and the back office under
    /// `/admin/` (`--public-site`); the sign-up app links there, so that a person who came to try
    /// obop does not land on a public site that is empty on a new instance (docs/ISSUES.md AA15).
    /// The path starts and, but for the root, ends with a slash.
    fn admin_path(&self) -> &'static str {
        "/admin/"
    }
    /// Move a running instance to `image` (a full reference such as
    /// `ghcr.io/spacecorps/obop:<commit>`): redeploy it and return only when the new version
    /// answers its health check. An error means the instance may be down or on either version;
    /// the caller stops and tells an operator.
    fn upgrade(
        &self,
        _slug: &str,
        _external_id: &str,
        _image: &str,
        _progress: Progress,
    ) -> Result<(), String> {
        Err("this provisioner cannot upgrade instances in place".into())
    }
    /// `upgrade`, which also gives the instance the settings that follow from its state now
    /// (D117), merged into the ones it has. This is what the control plane calls. The default
    /// gives nothing; a provisioner that overrides this gives its `upgrade` the body
    /// `self.upgrade_with(slug, external_id, image, &[], progress)`.
    fn upgrade_with(
        &self,
        slug: &str,
        external_id: &str,
        image: &str,
        _state_env: &[(&'static str, String)],
        progress: Progress,
    ) -> Result<(), String> {
        self.upgrade(slug, external_id, image, progress)
    }
    /// Give a running instance these settings beside the ones it has (one of the same name is
    /// replaced, every other one stays), start it again on the image and the data it has, and
    /// return only when it answers. This is how a free trial that became a paid plan gets its AI
    /// key (`subscribe`) and may call other services from then on (D117). It can be asked for
    /// again: the last values win. An error means the instance may be down, or may still run with
    /// the settings it had.
    fn configure(
        &self,
        _slug: &str,
        _external_id: &str,
        _vars: &[Var],
        _progress: Progress,
    ) -> Result<(), String> {
        Err("this provisioner cannot change the settings of a running instance".into())
    }
}

/// The slug a `configure` was for, and the settings it was given.
pub type Configured = (String, Vec<(String, String)>);

/// Records what it was asked to do. For tests.
#[derive(Default)]
pub struct Fake {
    pub created: Mutex<Vec<InstanceSpec>>,
    pub deleted: Mutex<Vec<String>>,
    pub fail_with: Mutex<Option<String>>,
    pub delete_delay: Mutex<std::time::Duration>,
    pub delete_fail: Mutex<Option<String>>,
    /// `(slug, image)` of each upgrade, in order.
    pub upgraded: Mutex<Vec<(String, String)>>,
    /// The settings that each call of `upgrade_with` gave, in order, whether it worked or not.
    pub upgrade_env: Mutex<Vec<StateEnv>>,
    /// Fail the upgrade of this slug.
    pub upgrade_fail_for: Mutex<Option<String>>,
    /// The image reported for new instances.
    pub image: Mutex<Option<String>>,
    /// How long an upgrade takes (so a page can show it running).
    pub upgrade_delay: Mutex<std::time::Duration>,
    /// Fail the next upgrade to this image (the rollback to the old one still succeeds).
    pub upgrade_fail_image: Mutex<Option<String>>,
    /// Fail the next `n` calls of `create` with this message, then work again.
    pub fail_first: Mutex<(u32, String)>,
    /// How many times `create` was called, failed or not.
    pub create_calls: Mutex<u32>,
    /// Like Sliplane, refuse a service name that is taken (and only then): `create` of a slug
    /// that was made and not deleted fails.
    pub strict_names: Mutex<bool>,
    /// A `create` that fails leaves its half-made service behind, as a provider can.
    pub residue_on_failure: Mutex<bool>,
    /// The slugs that exist now (made, or left half-made, and not deleted).
    pub live: Mutex<std::collections::BTreeSet<String>>,
    /// Panic inside `create` once (a provisioner that dies).
    pub panic_once: Mutex<bool>,
    /// Like Sliplane, take a service away only when `delete` is given its id: a `delete` with an
    /// empty `external_id` removes the database half and leaves the service, which a retry then
    /// meets as a name that is taken (with `strict_names`).
    pub service_needs_id: Mutex<bool>,
    /// The next `create` that has made its service waits on `coming_up` before it answers, as one
    /// that waits for the service to come up does, and only that one.
    pub wait_for_service: Mutex<bool>,
    /// The lock a `create` waits on when `wait_for_service` is set: a test that holds it keeps
    /// that `create` in its wait.
    pub coming_up: Mutex<()>,
    /// The `external_id` each successful `delete` was given, in order.
    pub deleted_ids: Mutex<Vec<String>>,
    /// The names something without a record holds (`name_taken`).
    pub held: Mutex<Vec<String>>,
    /// Fail `name_taken` with this message (a cell that does not answer).
    pub held_fail: Mutex<Option<String>>,
    /// The slug and the settings of each `configure`, in order.
    pub configured: Mutex<Vec<Configured>>,
    /// Fail every `configure` with this message.
    pub configure_fail: Mutex<Option<String>>,
    /// The lock every `configure` waits on: a test that holds it keeps one in the middle.
    pub configuring: Mutex<()>,
}

impl Fake {
    /// Fail the next `n` creates with `why`.
    pub fn fail_next(&self, n: u32, why: &str) {
        *self.fail_first.lock().unwrap() = (n, why.to_string());
    }
}

impl Provisioner for Fake {
    fn create(&self, spec: &InstanceSpec, progress: Progress) -> Result<Provisioned, String> {
        self.create_noting(spec, progress, &|_| {})
    }

    fn create_noting(
        &self,
        spec: &InstanceSpec,
        progress: Progress,
        on_service: OnService,
    ) -> Result<Provisioned, String> {
        progress("Creating the instance");
        *self.create_calls.lock().unwrap() += 1;
        if std::mem::take(&mut *self.panic_once.lock().unwrap()) {
            panic!("the provisioner died");
        }
        let strict = *self.strict_names.lock().unwrap();
        if strict && self.live.lock().unwrap().contains(&spec.slug) {
            return Err(format!("service obop-{} already exists", spec.slug));
        }
        let failure = {
            let mut first = self.fail_first.lock().unwrap();
            if first.0 > 0 {
                first.0 -= 1;
                Some(first.1.clone())
            } else {
                self.fail_with.lock().unwrap().clone()
            }
        };
        if let Some(e) = failure {
            if *self.residue_on_failure.lock().unwrap() {
                self.live.lock().unwrap().insert(spec.slug.clone());
            }
            return Err(e);
        }
        self.live.lock().unwrap().insert(spec.slug.clone());
        // The service exists and has its id; what is left is the wait for it to come up. Whether
        // this `create` is the one that waits is settled before the id is told, so whoever sees
        // the id knows that no other `create` will take that wait.
        let waits = std::mem::take(&mut *self.wait_for_service.lock().unwrap());
        on_service(&format!("fake-{}", spec.slug));
        if waits {
            drop(
                self.coming_up
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner),
            );
        }
        self.created.lock().unwrap().push(spec.clone());
        Ok(Provisioned {
            external_id: format!("fake-{}", spec.slug),
            url: format!("https://{}.fake.test", spec.slug),
        })
    }

    fn image(&self) -> Option<String> {
        self.image.lock().unwrap().clone()
    }

    fn upgrade(
        &self,
        slug: &str,
        external_id: &str,
        image: &str,
        progress: Progress,
    ) -> Result<(), String> {
        self.upgrade_with(slug, external_id, image, &[], progress)
    }

    fn upgrade_with(
        &self,
        slug: &str,
        _: &str,
        image: &str,
        state_env: &[(&'static str, String)],
        progress: Progress,
    ) -> Result<(), String> {
        self.upgrade_env.lock().unwrap().push(state_env.to_vec());
        progress("Redeploying the instance");
        std::thread::sleep(*self.upgrade_delay.lock().unwrap());
        if self.upgrade_fail_image.lock().unwrap().as_deref() == Some(image) {
            return Err("the new version did not answer its health check".into());
        }
        if self.upgrade_fail_for.lock().unwrap().as_deref() == Some(slug) {
            return Err("the new version did not answer its health check".into());
        }
        self.upgraded
            .lock()
            .unwrap()
            .push((slug.into(), image.into()));
        Ok(())
    }

    fn configure(
        &self,
        slug: &str,
        _: &str,
        vars: &[Var],
        progress: Progress,
    ) -> Result<(), String> {
        progress("Restarting the instance");
        drop(
            self.configuring
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        );
        if let Some(e) = self.configure_fail.lock().unwrap().clone() {
            return Err(e);
        }
        let vars = vars
            .iter()
            .map(|(k, v, _)| ((*k).to_string(), v.clone()))
            .collect();
        self.configured.lock().unwrap().push((slug.into(), vars));
        Ok(())
    }

    fn name_taken(&self, slug: &str) -> Result<bool, String> {
        if let Some(e) = self.held_fail.lock().unwrap().clone() {
            return Err(e);
        }
        Ok(self.held.lock().unwrap().iter().any(|h| h == slug))
    }

    fn delete(
        &self,
        _: &str,
        slug: &str,
        external_id: &str,
        progress: Progress,
    ) -> Result<(), String> {
        progress("Removing the instance");
        std::thread::sleep(*self.delete_delay.lock().unwrap());
        if let Some(e) = self.delete_fail.lock().unwrap().clone() {
            return Err(e);
        }
        if !external_id.is_empty() || !*self.service_needs_id.lock().unwrap() {
            self.live.lock().unwrap().remove(slug);
        }
        self.deleted_ids.lock().unwrap().push(external_id.into());
        self.deleted.lock().unwrap().push(slug.into());
        Ok(())
    }
}

/// Runs each instance as a child `obop serve` process on this machine, with its own SQLite
/// database. For local development of the platform itself and for trying it with no cloud.
pub struct Local {
    pub exe: std::path::PathBuf,
    pub data_dir: std::path::PathBuf,
    pub static_dir: Option<String>,
    backups: Option<(std::path::PathBuf, String)>,
    children: Mutex<std::collections::HashMap<String, Server>>,
}

/// A server this process started, and what it takes to start it again with other settings.
struct Server {
    child: std::process::Child,
    addr: String,
    env: Vec<(String, String)>,
}

impl Server {
    fn stop(mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Local {
    pub fn new(
        exe: std::path::PathBuf,
        data_dir: std::path::PathBuf,
        static_dir: Option<String>,
    ) -> Self {
        Self {
            exe,
            data_dir,
            static_dir,
            backups: None,
            children: Mutex::default(),
        }
    }

    pub fn with_backups(mut self, root: std::path::PathBuf, every: String) -> Self {
        self.backups = Some((root, every));
        self
    }

    // A name can be reused after deletion. Use a fresh directory and recovery key
    // per instance, independent of the control plane's secrets and copy targets.
    fn backup_settings(&self, instance: &str) -> Result<Vec<(String, String)>, String> {
        use std::io::Write;
        let Some((root, every)) = &self.backups else {
            return Ok(vec![]);
        };
        // Preserve the link to the control plane record for a restore, and give
        // a reprovisioning a fresh key without overwriting an earlier archive.
        if instance.is_empty()
            || !instance
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'-')
        {
            return Err("invalid instance id for backups".into());
        }
        let id = format!("{instance}-{}", uuid::Uuid::now_v7());
        let dir = root.join(&id);
        std::fs::create_dir_all(root)
            .map_err(|e| format!("cannot prepare instance backups: {e}"))?;
        std::fs::create_dir(&dir)
            .map_err(|e| format!("cannot create instance backup directory: {e}"))?;
        let key = crate::sliplane::new_secret_key()?;
        let key_path = self.data_dir.join(format!("backup-{id}.key"));
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options
            .open(&key_path)
            .map_err(|e| format!("cannot create instance backup key: {e}"))?;
        file.write_all(key.as_bytes())
            .and_then(|_| file.sync_all())
            .map_err(|e| format!("cannot persist instance backup key: {e}"))?;
        Ok(vec![
            ("OBOP_BACKUP_KEY".into(), key),
            ("OBOP_BACKUP_DIR".into(), dir.display().to_string()),
            ("OBOP_BACKUP_SCHEDULE".into(), every.clone()),
        ])
    }

    fn db_path(&self, slug: &str) -> std::path::PathBuf {
        self.data_dir.join(format!("{slug}.db"))
    }

    /// Start the server of `slug` on its database, with `env` as the settings that are its own, and
    /// wait until it listens.
    fn start(&self, slug: &str, addr: String, env: Vec<(String, String)>) -> Result<(), String> {
        let db = format!("sqlite://{}", self.db_path(slug).display());
        let mut cmd = std::process::Command::new(&self.exe);
        cmd.args(["serve", "--addr", &addr, "--db", &db]);
        // The control plane's own backup schedule, copy target and host name are its own: a tenant
        // that inherited them would run a second scheduler into the same directory (D73).
        for own in [
            "OBOP_BACKUP_SCHEDULE",
            "OBOP_BACKUP_DIR",
            "OBOP_BACKUP_KEY",
            "OBOP_BACKUP_KEY_PREVIOUS",
            "OBOP_BACKUP_COPY_DIR",
            "OBOP_BACKUP_COPY_DELETE",
            "OBOP_INSTANCE_BACKUP_DIR",
            "OBOP_INSTANCE_BACKUP_SCHEDULE",
            "OBOP_EXTENSION_GRANTS",
            "OBOP_WASM_HOST",
            "OBOP_HOST_ID",
        ] {
            cmd.env_remove(own);
        }
        // The control plane's own proxy master key, Stripe keys and Google client are never a
        // tenant's (D110); an instance gets its own AI key and nothing of the admin side.
        for own in CONTROL_ONLY_ENV {
            cmd.env_remove(own);
        }
        for own in [
            "OBOP_AI_KEY",
            "OBOP_AI_BASE_URL",
            "OBOP_AI_MODEL",
            "OBOP_AI_MODELS",
            "OBOP_AI_PLAN",
            "OBOP_AI_AUTONOMY",
            crate::trial::INDUSTRY_ENV,
            obop_connectors::net::OUTBOUND_ENV,
        ] {
            cmd.env_remove(own);
        }
        for (k, v) in &env {
            cmd.env(k, v);
        }
        if let Some(s) = &self.static_dir {
            cmd.args(["--static", s]);
        }
        let child = cmd
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .map_err(|e| format!("cannot start {}: {e}", self.exe.display()))?;
        self.children.lock().unwrap().insert(
            slug.to_string(),
            Server {
                child,
                addr: addr.clone(),
                env,
            },
        );
        for _ in 0..100 {
            if std::net::TcpStream::connect(&addr).is_ok() {
                return Ok(());
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        Err("the instance did not start listening".into())
    }
}

impl Provisioner for Local {
    /// `obop serve` without `--public-site`: the back office is the site at `/`.
    fn admin_path(&self) -> &'static str {
        "/"
    }

    fn create(&self, spec: &InstanceSpec, progress: Progress) -> Result<Provisioned, String> {
        progress("Preparing the database");
        std::fs::create_dir_all(&self.data_dir).map_err(|e| e.to_string())?;
        let db = format!("sqlite://{}", self.db_path(&spec.slug).display());
        // Seed the first admin before the server starts.
        let backend = obop_storage::open(&db)?;
        obop_auth::Auth::new(backend).create_hosted_user(
            &spec.owner_email,
            &spec.password_hash,
            &[obop_commands::ADMIN_GROUP.to_string()],
            spec.launch_key
                .as_deref()
                .map(|key| (spec.control_url.as_str(), key)),
        )?;
        progress("Starting the server");
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .and_then(|l| l.local_addr())
            .map_err(|e| e.to_string())?
            .port();
        let addr = format!("127.0.0.1:{port}");
        let mut env = self.backup_settings(&spec.id)?;
        if !spec.update_token.is_empty() && !spec.control_url.is_empty() {
            env.push(("OBOP_UPDATE_TOKEN".to_string(), spec.update_token.clone()));
            env.push(("OBOP_UPDATE_URL".to_string(), spec.control_url.clone()));
        }
        if let Some(ai) = &spec.ai {
            env.extend(ai.vars().into_iter().map(|(k, v, _)| (k.to_string(), v)));
        }
        for (k, v) in &spec.state_env {
            env.push(((*k).to_string(), v.clone()));
        }
        self.start(&spec.slug, addr.clone(), env)?;
        Ok(Provisioned {
            external_id: port.to_string(),
            url: format!("http://{addr}"),
        })
    }

    /// Stop the server and start it again on the same address and the same database file. Only one
    /// that this process started can be: after a restart of the control plane nothing here knows
    /// the servers that were left running.
    fn configure(
        &self,
        slug: &str,
        _: &str,
        vars: &[Var],
        progress: Progress,
    ) -> Result<(), String> {
        let server = self
            .children
            .lock()
            .unwrap()
            .remove(slug)
            .ok_or("this control plane did not start the server of the instance")?;
        progress("Restarting the instance");
        let (addr, mut env) = (server.addr.clone(), server.env.clone());
        server.stop();
        env.retain(|(k, _)| !vars.iter().any(|(name, _, _)| name == k));
        env.extend(vars.iter().map(|(k, v, _)| ((*k).to_string(), v.clone())));
        self.start(slug, addr, env)
    }

    /// A database file of that name is there. No instance on record has the name when this is
    /// asked, so the file is from elsewhere (another control plane's records, the same folder).
    fn name_taken(&self, slug: &str) -> Result<bool, String> {
        Ok(self.db_path(slug).exists())
    }

    fn delete(&self, _: &str, slug: &str, _: &str, progress: Progress) -> Result<(), String> {
        progress("Stopping the server and removing its data");
        if let Some(server) = self.children.lock().unwrap().remove(slug) {
            server.stop();
        }
        for ext in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{ext}", self.db_path(slug).display()));
        }
        Ok(())
    }
}

#[test]
fn local_backup_keys_and_destinations_are_per_instance() {
    use std::collections::BTreeMap;
    let data = std::env::temp_dir().join(format!("obop-instance-backup-{}", uuid::Uuid::now_v7()));
    std::fs::create_dir(&data).unwrap();
    let local = Local::new("obop".into(), data.clone(), None);
    assert!(local.backup_settings("a").unwrap().is_empty());
    let local = local.with_backups(data.join("archives"), "24h".into());
    let instance = |id| {
        local
            .backup_settings(id)
            .unwrap()
            .into_iter()
            .collect::<BTreeMap<_, _>>()
    };
    let a = instance("tenant-a");
    let b = instance("tenant-b");
    assert!(a["OBOP_BACKUP_DIR"].contains("tenant-a-"));
    assert!(local.backup_settings("../other").is_err());
    assert!(a["OBOP_BACKUP_KEY"] != b["OBOP_BACKUP_KEY"]);
    assert_ne!(a["OBOP_BACKUP_DIR"], b["OBOP_BACKUP_DIR"]);
    for env in [a, b] {
        let dir = std::path::Path::new(&env["OBOP_BACKUP_DIR"]);
        let id = dir.file_name().unwrap().to_str().unwrap();
        assert_eq!(env["OBOP_BACKUP_SCHEDULE"], "24h");
        let path = data.join(format!("backup-{id}.key"));
        let key = std::fs::read_to_string(&path).unwrap();
        assert!(key.len() == 64 && key == env["OBOP_BACKUP_KEY"]);
        std::fs::remove_file(path).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }
    std::fs::remove_dir(data.join("archives")).unwrap();
    std::fs::remove_dir(data).unwrap();
}
