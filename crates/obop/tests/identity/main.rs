//! Sign-in and authenticated workflows against the assembled application.

use obop::app;

#[path = "../support/brand_page.rs"]
mod brand_page;
#[path = "../support/brand_row_tests.rs"]
mod brand_row_tests;
#[path = "../support/login.rs"]
mod login;
#[path = "../support/mfa.rs"]
mod mfa;
#[path = "../support/service_account.rs"]
mod service_account;

mod account_tests;
mod ai_tests;
mod import_map_tests;
mod mileage_tests;
mod plans_mail_tests;
mod platform_hosted_tests;
mod sso_tests;
