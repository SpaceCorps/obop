//! Module routes through the HTTP router.

use obop::app;

#[path = "../support/login.rs"]
mod login;
#[path = "../support/route_client.rs"]
mod route_client;

mod document_routes_tests;
mod literal_headers_tests;
mod passthrough_tests;
mod route_shape_tests;
mod routes_tests;
