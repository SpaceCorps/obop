//! Single-use isolated ext process. No argument, path or executable comes
//! from the package. The environment and service credentials stay behind.
use std::io::{Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

const FAILED: &str = "component failed validation or exceeded its limits";

pub(super) fn validate(exe: &Path, value: i64, bytes: Vec<u8>) -> Result<(), String> {
    static SLOT: Mutex<()> = Mutex::new(());
    let _slot = SLOT
        .try_lock()
        .map_err(|_| "another component is running")?;
    if !exe.is_absolute() {
        return Err("OBOP_WASM_HOST must be an absolute path".into());
    }
    let mut cmd = Command::new(exe);
    cmd.env_clear()
        .current_dir(exe.parent().ok_or(FAILED)?)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let mut child = cmd
        .spawn()
        .map_err(|_| "could not start the component host")?;
    let mut stdin = child.stdin.take().ok_or(FAILED)?;
    let writer = std::thread::Builder::new().spawn(move || {
        stdin.write_all(&value.to_le_bytes())?;
        stdin.write_all(&bytes)
    });
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                if !status.success() {
                    return Err(FAILED.into());
                }
                break;
            }
            Ok(None) if started.elapsed() < Duration::from_secs(3) && writer.is_ok() => {
                std::thread::sleep(Duration::from_millis(5));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(FAILED.into());
            }
        }
    }
    writer
        .map_err(|_| FAILED)?
        .join()
        .map_err(|_| FAILED)?
        .map_err(|_| FAILED)?;
    let mut result = Vec::new();
    child
        .stdout
        .take()
        .ok_or(FAILED)?
        .take(2)
        .read_to_end(&mut result)
        .map_err(|_| FAILED)?;
    match result.as_slice() {
        [1] => Ok(()),
        [0] => Err("the component rejected the record".into()),
        _ => Err(FAILED.into()),
    }
}
