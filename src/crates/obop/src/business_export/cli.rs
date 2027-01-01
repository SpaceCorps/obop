use super::{STANDARD, archive};
use crate::{Exit, Opts, dispatch_call, fail, open_app_for_calls, principal};
use base64::Engine as _;
use obop_commands::Value;
use serde_json::json;
use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::{Seek, Write};

pub(crate) fn run(opts: &Opts, args: &[&str]) -> Exit {
    if let ["verify", path] = args {
        archive::verify(File::open(path).map_err(|e| fail(&e.to_string()))?)
            .map_err(|e| fail(&e.to_string()))?;
        println!("All business export file digests match.");
        return Ok(());
    }
    let path = match args {
        ["export", "--output", path]
        | ["export", "--output", path, "--wait"]
        | ["export", "--wait", "--output", path] => *path,
        _ => {
            return Err(fail(
                "usage: obop business export --output PATH.tar [--wait] | obop business verify PATH.tar",
            ));
        }
    };
    let app = open_app_for_calls(opts)?;
    let owner = principal(&app, opts)?;
    let session = opts.token.as_deref().ok_or_else(|| fail(super::STEP_UP))?;
    let call = |command: &str, body| {
        dispatch_call(&app, &owner, command, &Value::from_json(&body))
            .map(|r| r.0)
            .map_err(|(e, code)| {
                eprintln!("{e}");
                std::process::ExitCode::from(if e.contains("step_up_required") {
                    12
                } else {
                    code
                })
            })
    };
    let mut options = File::options();
    options.create_new(true).read(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let job = call("business.export", json!({"session":session,"wait":true}))?;
    if job["state"] != "ready" {
        return Err(fail("business export failed"));
    }
    let mut out = options.open(path).map_err(|e| fail(&e.to_string()))?;
    let mut digest = Sha256::new();
    for index in 0..job["chunks"]
        .as_u64()
        .ok_or_else(|| fail("missing export parts"))?
    {
        let part = call(
            "business.download",
            json!({"session":session,"id":job["id"],"part":index}),
        )?;
        let data = STANDARD
            .decode(
                part["data"]
                    .as_str()
                    .ok_or_else(|| fail("missing export part"))?,
            )
            .map_err(|_| fail("invalid export part"))?;
        digest.update(&data);
        out.write_all(&data).map_err(|e| fail(&e.to_string()))?;
    }
    if job["sha256"] != obop_keys::hex(&digest.finalize()) {
        return Err(fail("archive digest mismatch"));
    }
    out.sync_all()
        .and_then(|_| out.rewind())
        .and_then(|_| archive::verify(out))
        .map_err(|e| fail(&e.to_string()))?;
    println!(
        "Verified {path} ({} bytes, SHA-256 {}). Keep this unencrypted archive private.",
        job["bytes"], job["sha256"]
    );
    Ok(())
}
