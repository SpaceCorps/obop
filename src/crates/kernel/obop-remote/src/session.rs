use serde_json::{Value as J, json};
use std::path::{Path, PathBuf};

/// Where the sign-in is kept: `OBOP_CONFIG_DIR`, else `.config/obop/cli` in the home directory.
pub fn config_dir() -> Result<PathBuf, String> {
    if let Some(dir) = std::env::var_os("OBOP_CONFIG_DIR") {
        return Ok(PathBuf::from(dir));
    }
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .ok_or("no home directory: set OBOP_CONFIG_DIR")?;
    Ok(PathBuf::from(home).join(".config").join("obop").join("cli"))
}

/// One stored sign-in. No password is kept.
pub struct Session {
    pub url: String,
    pub user: String,
    /// `agent`, `session` or `token`.
    pub kind: String,
    pub token: String,
}

const FILE: &str = "session.json";

impl Session {
    pub fn save(&self, dir: &Path) -> Result<(), String> {
        let failed =
            |e: std::io::Error| format!("cannot store the sign-in in {}: {e}", dir.display());
        std::fs::create_dir_all(dir).map_err(failed)?;
        let path = dir.join(FILE);
        let text =
            json!({"url": self.url, "user": self.user, "kind": self.kind, "token": self.token})
                .to_string();
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        // Only the owner reads it; on Windows the home directory is already private.
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let mut file = options.open(&path).map_err(failed)?;
        std::io::Write::write_all(&mut file, text.as_bytes()).map_err(failed)
    }

    pub fn load(dir: &Path) -> Result<Option<Self>, String> {
        let path = dir.join(FILE);
        let text = match std::fs::read_to_string(&path) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(format!("cannot read {}: {e}", path.display())),
        };
        let v: J = serde_json::from_str(&text)
            .map_err(|_| format!("{} is damaged: sign in again", path.display()))?;
        let field = |name: &str| v[name].as_str().unwrap_or("").to_string();
        Ok(Some(Self {
            url: field("url"),
            user: field("user"),
            kind: field("kind"),
            token: field("token"),
        }))
    }

    /// Whether there was one to delete.
    pub fn remove(dir: &Path) -> Result<bool, String> {
        match std::fs::remove_file(dir.join(FILE)) {
            Ok(()) => Ok(true),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(e) => Err(format!("cannot delete the sign-in: {e}")),
        }
    }
}
