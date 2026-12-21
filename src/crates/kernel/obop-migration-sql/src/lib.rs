//! DDL classification and validation of module-owned SQL migrations.

pub mod ddl;
pub mod sqllint;

#[cfg(test)]
mod sqllint_escape_tests;
#[cfg(test)]
mod sqllint_forms_tests;
#[cfg(test)]
mod sqllint_round3_tests;
#[cfg(test)]
mod sqllint_round4_tests;
#[cfg(test)]
mod sqllint_round5_tests;
#[cfg(test)]
mod sqllint_tests;
