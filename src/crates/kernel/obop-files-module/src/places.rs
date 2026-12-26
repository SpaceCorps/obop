//! The places uploaded files can be kept in, built from what is connected in obop.
//!
//! The Google Drive is the one of the Google Drive page (its sign-in and its workspace drive); an
//! S3 bucket is a connection with the provider `s3_storage` and a Microsoft 365 site one that signs
//! in as an application (`microsoft_files`). All are read at every use, so a change needs no
//! restart. What this module keeps itself is one record: which place is in use,
//! which have been (their files are still looked for), the folder it made in the Drive and the
//! sealed key of the files in buckets.

use obop_blob_gdrive::DriveBytes;
use obop_blob_graph::{GraphBytes, Site};
use obop_blob_route::Places;
use obop_blob_s3::S3Bytes;
use obop_connectors::Runtime;
use obop_connectors::catalog::{Engine, Provider};
use obop_connectors::drive::State;
use obop_connectors::model::{CONNECTION, Connection};
use obop_storage::blob::{BlobBytes, Named};
use obop_storage::{Backend, Fields, Result};
use serde_json::{Value as J, json};
use std::collections::HashMap;
use std::io::Read;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// The server's own store.
pub const OWN: &str = "obop";
/// The connected Google Drive.
pub const DRIVE: &str = "google_drive";
/// The provider of a connection that is an S3 bucket.
pub const S3_PROVIDER: &str = "s3_storage";

/// The kind of a place on a SharePoint site or a OneDrive for Business.
pub const MICROSOFT: &str = "microsoft";

/// What kind of place a connection of this provider is, if it is one.
fn kind_of(p: &Provider) -> Option<&'static str> {
    if p.engine != Engine::Storage {
        None
    } else if p.app_only.is_some() {
        Some(MICROSOFT)
    } else {
        Some("s3")
    }
}

/// The record of the choice (`obop_keys::reseal` names its sealed field).
pub const SETTINGS: &str = "obop_file_storage";
const SETTINGS_ID: &str = "instance";
const PURPOSE_KEY: &str = "file-storage-key";

/// The folder obop makes in the workspace drive.
const FOLDER: &str = "obop files";

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Settings {
    /// The place in use; empty or `obop` is the server's own.
    pub active: String,
    /// Places that have been in use and may still hold files.
    pub used: Vec<String>,
    pub drive_folder: String,
    /// The shared drive of that folder; empty is My Drive.
    pub drive_id: String,
    pub drive_name: String,
}

impl Settings {
    fn from_fields(f: &Fields) -> Self {
        let s = |k: &str| f.get(k).and_then(J::as_str).unwrap_or("").to_string();
        Self {
            active: s("active"),
            used: s("used")
                .split(',')
                .filter(|x| !x.is_empty())
                .map(str::to_string)
                .collect(),
            drive_folder: s("drive_folder"),
            drive_id: s("drive_id"),
            drive_name: s("drive_name"),
        }
    }

    pub fn active(&self) -> &str {
        if self.active.is_empty() {
            OWN
        } else {
            &self.active
        }
    }
}

/// One place as the back office shows it.
#[derive(Debug, Clone)]
pub struct Place {
    pub id: String,
    pub name: String,
    pub kind: &'static str,
    /// ready | not_connected | error
    pub state: &'static str,
    pub detail: String,
}

/// What a store was built from, and the store.
type Built = (String, Arc<dyn BlobBytes>);

pub struct FilePlaces {
    rt: Arc<Runtime>,
    /// A store per place with what it was built from, so its access token and ids are reused.
    built: Mutex<HashMap<String, Built>>,
}

/// A place that has held files and cannot be reached now: every question is answered with why,
/// so that a file in it is never reported as missing.
struct Unreachable(String);

impl BlobBytes for Unreachable {
    fn put(&self, _: &str, _: &[u8]) -> Result<()> {
        Err(self.0.clone())
    }
    fn open(&self, _: &str) -> Result<Option<Box<dyn Read + Send>>> {
        Err(self.0.clone())
    }
    fn delete(&self, _: &str) -> Result<bool> {
        Err(self.0.clone())
    }
    fn keys(&self) -> Result<Vec<String>> {
        Err(self.0.clone())
    }
}

impl FilePlaces {
    pub fn new(rt: Arc<Runtime>) -> Arc<Self> {
        Arc::new(Self {
            rt,
            built: Mutex::default(),
        })
    }

    fn backend(&self) -> &dyn Backend {
        &*self.rt.backend
    }

    pub fn settings(&self) -> Result<Settings> {
        Ok(self
            .backend()
            .get(SETTINGS, SETTINGS_ID)?
            .map(|f| Settings::from_fields(&f))
            .unwrap_or_default())
    }

    fn write(&self, f: Fields) -> Result<()> {
        if !self.backend().update(SETTINGS, SETTINGS_ID, &f)? {
            // The first write; two at once are settled by the second trying again as an update.
            if self.backend().insert(SETTINGS, SETTINGS_ID, &f).is_err() {
                self.backend().update(SETTINGS, SETTINGS_ID, &f)?;
            }
        }
        Ok(())
    }

    fn save(&self, s: &Settings) -> Result<()> {
        let v = json!({
            "active": s.active, "used": s.used.join(","), "drive_folder": s.drive_folder,
            "drive_id": s.drive_id, "drive_name": s.drive_name,
        });
        let J::Object(f) = v else { unreachable!() };
        self.write(f)
    }

    /// The key that seals files in buckets: made once, kept sealed under the server's key.
    fn key(&self) -> Result<String> {
        let stored = |b: &dyn Backend| -> Result<Option<String>> {
            Ok(b.get(SETTINGS, SETTINGS_ID)?
                .and_then(|f| f.get("file_key").and_then(J::as_str).map(str::to_string))
                .filter(|k| !k.is_empty()))
        };
        if let Some(k) = stored(self.backend())? {
            return self.rt.secrets.open(PURPOSE_KEY, &k).map_err(|_| {
                "the key of the files in the bucket cannot be opened with OBOP_SECRET_KEY".into()
            });
        }
        // One process makes it: a second key would hide the files of the first.
        let _held = self.backend().lock(SETTINGS)?;
        if let Some(k) = stored(self.backend())? {
            return self.rt.secrets.open(PURPOSE_KEY, &k);
        }
        let mut raw = [0u8; 32];
        getrandom::fill(&mut raw).map_err(|e| e.to_string())?;
        let key: String = raw.iter().map(|b| format!("{b:02x}")).collect();
        let mut f = Fields::new();
        f.insert(
            "file_key".into(),
            self.rt.secrets.seal(PURPOSE_KEY, &key).into(),
        );
        self.write(f)?;
        Ok(key)
    }

    fn drive_config(&self, folder: &str, drive: &str) -> Result<obop_blob_gdrive::Config> {
        let c = self
            .rt
            .drive_credentials()?
            .ok_or("Google Drive is not connected: sign in again on the Google Drive page")?;
        if !c.can_write() {
            return Err("the Google sign-in only allows reading: sign in again on the Google Drive page and allow creating files".into());
        }
        Ok(obop_blob_gdrive::Config {
            folder_id: folder.into(),
            client_id: c.client_id,
            client_secret: c.client_secret,
            refresh_token: c.refresh_token,
            api_base: c.api_base,
            token_url: c.token_url,
            retry_pause: Duration::from_millis(500),
            max_attempts: 4,
            shared_drive: (!drive.is_empty()).then(|| drive.to_string()),
            readable: true,
        })
    }

    fn cached(
        &self,
        id: &str,
        made_of: String,
        make: impl FnOnce() -> Result<Arc<dyn BlobBytes>>,
    ) -> Result<Arc<dyn BlobBytes>> {
        let mut m = self.built.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((k, s)) = m.get(id)
            && *k == made_of
        {
            return Ok(s.clone());
        }
        let s = make()?;
        m.insert(id.into(), (made_of, s.clone()));
        Ok(s)
    }

    /// The store of a storage connection.
    fn connected(&self, id: &str) -> Result<Arc<dyn BlobBytes>> {
        let c = Connection::load(self.backend(), id)
            .map_err(|_| "the connection of this storage is gone".to_string())?;
        let p = self.rt.provider(&c.provider);
        let Some((p, kind)) = p.and_then(|p| kind_of(&p).map(|k| (p, k))) else {
            return Err("that connection is not a file storage".into());
        };
        // The stores have clients of their own, so the switch is asked here (D117).
        self.rt.egress.may_call(&p).map_err(|r| r.to_string())?;
        if !c.is_connected() {
            return Err(format!("{} is {}, not connected", c.name, c.state));
        }
        if kind == MICROSOFT {
            self.microsoft(&c, &p)
        } else {
            self.s3(&c)
        }
    }

    fn microsoft(&self, c: &Connection, p: &Provider) -> Result<Arc<dyn BlobBytes>> {
        let site = Site::parse(c.cfg("site"))?;
        // Graph is at the host its scope names.
        let api_base = p
            .app_only
            .as_ref()
            .and_then(|a| url::Url::parse(a.scope).ok())
            .map(|u| u.origin().ascii_serialization())
            .ok_or("this provider names no service")?;
        let (rt, id) = (self.rt.clone(), c.id.clone());
        // The token is asked for at every request, so a new secret needs no new store.
        let made_of = format!("{api_base}\n{site:?}");
        self.cached(&c.id, made_of, || {
            Ok(Arc::new(GraphBytes::new(obop_blob_graph::Config {
                site,
                token: Arc::new(move |refused| rt.storage_token(&id, refused)),
                api_base,
                retry_pause: Duration::from_millis(500),
                max_attempts: 4,
            })))
        })
    }

    fn s3(&self, c: &Connection) -> Result<Arc<dyn BlobBytes>> {
        let creds = self.rt.credentials(c)?;
        let secret = |k: &str| creds.get(k).and_then(J::as_str).unwrap_or("").to_string();
        let key = self.key()?;
        let prefix = c.cfg("prefix").trim_matches('/');
        let place = if prefix.is_empty() {
            c.cfg("bucket").to_string()
        } else {
            format!("{}/{prefix}", c.cfg("bucket"))
        };
        let vars = |name: &str| -> Option<String> {
            Some(match name {
                "OBOP_S3_ENDPOINT" => c.cfg("endpoint").to_string(),
                "OBOP_S3_REGION" => c.cfg("region").to_string(),
                "OBOP_S3_ACCESS_KEY_ID" => secret("access_key_id"),
                "OBOP_S3_SECRET_ACCESS_KEY" => secret("secret_access_key"),
                "OBOP_BLOB_KEY" => key.clone(),
                _ => return None,
            })
            .filter(|v| !v.is_empty())
        };
        let made_of = format!(
            "{}\n{place}\n{}",
            c.credentials,
            J::Object(c.config.clone())
        );
        self.cached(&c.id, made_of, || {
            let cfg = obop_blob_s3::Config::from_vars(&place, &vars)?;
            // The address passes what every connection's does: https and a public address.
            let url = c.cfg("endpoint").to_string();
            let host = url::Url::parse(&url)
                .ok()
                .and_then(|u| u.host_str().map(String::from))
                .ok_or("the endpoint is not an address")?;
            self.rt
                .client
                .vet(&url, &[host])
                .map_err(|e| format!("the endpoint is refused: {e}"))?;
            Ok(Arc::new(S3Bytes::new(cfg)?))
        })
    }

    /// The store of the place `id` (not `obop`).
    pub fn store(&self, id: &str, s: &Settings) -> Result<Arc<dyn BlobBytes>> {
        if id != DRIVE {
            return self.connected(id);
        }
        if s.drive_folder.is_empty() {
            return Err("obop has no folder in the Google Drive yet: choose it again".into());
        }
        let cfg = self.drive_config(&s.drive_folder, &s.drive_id)?;
        let made_of = [
            &cfg.folder_id,
            &cfg.client_id,
            &cfg.client_secret,
            &cfg.refresh_token,
            &cfg.api_base,
        ]
        .map(String::as_str)
        .join("\n");
        self.cached(id, made_of, || Ok(Arc::new(DriveBytes::new(cfg)?)))
    }

    /// Every place there is to choose from, the server's own first.
    pub fn list(&self) -> Result<Vec<Place>> {
        let s = self.settings()?;
        let mut out = vec![Place {
            id: OWN.into(),
            name: "obop".into(),
            kind: OWN,
            state: "ready",
            detail: String::new(),
        }];
        let d = self.rt.drive_status()?;
        let drive_name = if s.drive_folder.is_empty() {
            d.workspace_name.clone()
        } else {
            s.drive_name.clone()
        };
        out.push(Place {
            id: DRIVE.into(),
            name: "Google Drive".into(),
            kind: DRIVE,
            state: match d.state {
                State::Connected if d.write_granted => "ready",
                State::Error => "error",
                _ => "not_connected",
            },
            detail: [d.account.as_str(), drive_name.as_str()]
                .into_iter()
                .filter(|x| !x.is_empty())
                .collect::<Vec<_>>()
                .join(", "),
        });
        for (id, f) in self.backend().list(CONNECTION)? {
            let c = Connection::from_fields(&id, &f)?;
            let gone = c.state == "revoked" && !s.used.contains(&id) && s.active != id;
            let Some(kind) = self.rt.provider(&c.provider).as_ref().and_then(kind_of) else {
                continue;
            };
            if gone {
                continue;
            }
            out.push(Place {
                name: c.name.clone(),
                kind,
                state: match c.state.as_str() {
                    "connected" => "ready",
                    "error" => "error",
                    _ => "not_connected",
                },
                detail: c
                    .cfg(if kind == MICROSOFT { "site" } else { "bucket" })
                    .to_string(),
                id,
            });
        }
        Ok(out)
    }

    /// Store a small file in the place, read it back and delete it.
    pub fn check(&self, id: &str) -> Result<()> {
        if id == OWN {
            return Ok(());
        }
        let mut s = self.settings()?;
        if id == DRIVE {
            self.folder(&mut s)?;
        }
        round_trip(&*self.store(id, &s)?)
    }

    /// Make sure obop has its folder in the workspace drive.
    fn folder(&self, s: &mut Settings) -> Result<()> {
        if !s.drive_folder.is_empty() {
            return Ok(());
        }
        let (id, name) = self
            .rt
            .drive_workspace()
            .ok_or("choose the workspace drive on the Google Drive page first")?;
        let my_drive = id == "root";
        let drive = if my_drive { "" } else { id.as_str() };
        // The parent of a folder at the top of a shared drive is the drive's own id.
        let maker =
            DriveBytes::new(self.drive_config(if my_drive { "root" } else { drive }, drive)?)?;
        s.drive_folder = maker.create_folder(FOLDER, (!my_drive).then_some(drive))?;
        s.drive_id = drive.into();
        s.drive_name = name;
        self.save(s)
    }

    /// Keep new files in the place `id` from now on. It is tried first.
    pub fn use_place(&self, id: &str) -> Result<()> {
        self.check(id)?;
        let mut s = self.settings()?;
        let before = s.active().to_string();
        for x in [before.as_str(), id] {
            if x != OWN && !s.used.iter().any(|u| u == x) {
                s.used.push(x.into());
            }
        }
        s.active = id.into();
        self.save(&s)
    }

    /// Every file is in the place in use: the others are not asked any more.
    pub fn all_moved(&self) -> Result<()> {
        let mut s = self.settings()?;
        s.used.retain(|u| *u == s.active);
        if s.active != DRIVE {
            s.drive_folder.clear();
            s.drive_id.clear();
            s.drive_name.clear();
        }
        self.save(&s)
    }
}

impl Places for FilePlaces {
    fn active(&self) -> Result<Option<Arc<dyn BlobBytes>>> {
        let s = self.settings()?;
        match s.active() {
            OWN => Ok(None),
            id => Ok(Some(
                self.store(id, &s)
                    .unwrap_or_else(|e| Arc::new(Unreachable(e))),
            )),
        }
    }

    fn others(&self) -> Result<Vec<Arc<dyn BlobBytes>>> {
        let s = self.settings()?;
        Ok(s.used
            .iter()
            .filter(|u| *u != s.active())
            .map(|u| {
                self.store(u, &s)
                    .unwrap_or_else(|e| Arc::new(Unreachable(e)))
            })
            .collect())
    }
}

fn round_trip(store: &dyn BlobBytes) -> Result<()> {
    let mut raw = [0u8; 32];
    getrandom::fill(&mut raw).map_err(|e| e.to_string())?;
    let text: String = raw.iter().map(|b| format!("{b:02x}")).collect();
    let body = format!("obop storage check {text}");
    let key = obop_storage::blob::id_of(body.as_bytes());
    store.put_named(
        &key,
        body.as_bytes(),
        Named {
            name: "obop storage check.txt",
            content_type: "text/plain",
        },
    )?;
    let read = store.open(&key).and_then(|r| {
        let mut out = Vec::new();
        if let Some(mut r) = r {
            r.read_to_end(&mut out).map_err(|e| e.to_string())?;
        }
        Ok(out)
    });
    let deleted = store.delete(&key);
    if read? != body.as_bytes() {
        return Err("the test file did not come back as it was stored".into());
    }
    if !deleted? {
        return Err("the test file could not be deleted again".into());
    }
    Ok(())
}
