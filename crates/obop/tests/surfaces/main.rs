//! HTTP, discovery, MCP and public site behavior through the assembled application.

use obop::app;

#[path = "../support/brand_row_tests.rs"]
mod brand_row_tests;
#[path = "../support/lead.rs"]
mod lead;
#[path = "../support/login.rs"]
mod login;
#[path = "../support/pin.rs"]
mod pin;

mod brand_docs_tests;
mod cors_tests;
mod drive_tests;
mod health_tests;
mod mcp_tests;
mod one_way_tests;
mod plans_http_tests;
mod public_site_tests;
mod shell_pin_tests;
mod shell_tests;
