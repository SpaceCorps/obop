//! CLI adapter for the same SIE operations as the typed commands.

use obop_finance::sie::{Env, export, import};

pub struct ExportArgs<'a> {
    pub year: &'a str,
    pub out: Option<&'a str>,
}

pub struct ImportArgs<'a> {
    pub file: &'a str,
    pub dry_run: bool,
    pub post: bool,
    pub default_account_types: bool,
    pub account_types: Option<&'a str>,
}

pub fn export_cli(o: &super::Opts, a: &ExportArgs) -> super::Exit {
    let year: u16 = a
        .year
        .parse()
        .ok()
        .filter(|y| (1000..=9999).contains(y))
        .ok_or_else(|| super::fail("usage: obop sie export --year YYYY [--out FILE] [--db URL]"))?;
    let app = super::open_app_with(o, false)?;
    let p = super::principal(&app, o)?;
    let env = Env {
        d: &app.dispatcher,
        store: &app.store,
    };
    let done = export::export(env, &p, year).map_err(|e| super::fail(&format!("error: {e}")))?;
    for n in &done.notes {
        eprintln!("note: {n}");
    }
    let target = a.out.map_or_else(|| done.filename.clone(), String::from);
    std::fs::write(&target, &done.bytes)
        .map_err(|e| super::fail(&format!("cannot write {target}: {e}")))?;
    println!(
        "wrote {target}: {} account(s), {} voucher(s), {} to {}, {} byte(s), sha256 {}",
        done.accounts,
        done.vouchers,
        done.from,
        done.to,
        done.bytes.len(),
        done.sha256
    );
    Ok(())
}

pub fn import_cli(o: &super::Opts, a: &ImportArgs) -> super::Exit {
    let bytes =
        std::fs::read(a.file).map_err(|e| super::fail(&format!("cannot read {}: {e}", a.file)))?;
    let account_types = match a.account_types {
        Some(f) => Some(
            std::fs::read_to_string(f)
                .map_err(|e| super::fail(&format!("cannot read {f}: {e}")))?,
        ),
        None => None,
    };
    // The demo seed would put fake contacts into the database that receives real books.
    let app = super::open_app_with(o, false)?;
    let p = super::principal(&app, o)?;
    let env = Env {
        d: &app.dispatcher,
        store: &app.store,
    };
    let opts = import::Options {
        dry_run: a.dry_run,
        post: a.post,
        default_account_types: a.default_account_types,
        account_types,
        wait_on_rate_limit: true,
    };
    match import::import(env, &p, &bytes, &opts) {
        Ok(rep) => {
            print!("{rep}");
            Ok(())
        }
        Err(rep) => {
            print!("{rep}");
            Err(super::fail(if a.dry_run {
                "the dry run found problems; nothing was written"
            } else {
                "the import did not complete (see PROBLEMS); a run again resumes where it stopped"
            }))
        }
    }
}
