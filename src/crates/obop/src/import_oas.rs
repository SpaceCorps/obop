//! Command-line options and reporting for the OAS importer.

use obop_import_oas::{Destination, Options, import};
use std::path::Path;

pub struct Args<'a> {
    pub from: &'a str,
    pub documents: Option<&'a str>,
    pub dry_run: bool,
    pub post: bool,
    pub drafts: bool,
    pub allow_broken_chain: bool,
    pub default_account_types: bool,
    pub account_types: Option<&'a str>,
}

pub fn run_cli(o: &super::Opts, a: &Args) -> super::Exit {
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
    let opts = Options {
        dry_run: a.dry_run,
        post: a.post,
        drafts: a.drafts,
        allow_broken_chain: a.allow_broken_chain,
        default_account_types: a.default_account_types,
        account_types,
        documents: a.documents.map(String::from),
    };
    let dest = Destination {
        dispatcher: &app.dispatcher,
        store: &app.store,
    };
    match import(dest, &p, Path::new(a.from), &opts) {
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
