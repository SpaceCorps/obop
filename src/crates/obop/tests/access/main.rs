//! OAuth, passkeys, enrolment and branded sign-in through the public host API.

use obop::app;

#[path = "../support/accounts.rs"]
mod accounts;
#[path = "../support/brand_page.rs"]
mod brand_page;
#[path = "../support/brand_row_tests.rs"]
mod brand_row_tests;
#[path = "../support/login.rs"]
mod login;
#[path = "../support/mfa.rs"]
mod mfa;

mod brand_enrol_tests;
mod brand_http_tests;
mod oauth_tests;
mod passkey_tests;
mod record_rules;
mod setup_tests;
