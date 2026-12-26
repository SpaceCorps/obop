//! The check of an e-invoice file (EN 16931: XRechnung and Peppol BIS Billing 3.0), for
//! `obop e_document validate FILE`. The file is read and never stored.

use obop_edi::{EInvoice, Finding, ReadError, Severity};
use std::fmt;

/// What the check of one file found.
#[derive(Debug)]
pub struct Report {
    result: Result<(EInvoice, Vec<Finding>), ReadError>,
}

/// Read and check the bytes of an e-invoice file.
pub fn check(bytes: &[u8]) -> Report {
    Report {
        result: obop_edi::read(bytes).map(|invoice| {
            let findings = obop_edi::validate(&invoice);
            (invoice, findings)
        }),
    }
}

impl Report {
    /// The file was read and breaks none of the rules checked. Warnings do not count.
    pub fn ok(&self) -> bool {
        matches!(&self.result, Ok((_, findings)) if !findings.iter().any(Finding::is_fatal))
    }

    fn of(&self, severity: Severity) -> Vec<&Finding> {
        let findings = self.result.as_ref().map_or(&[][..], |(_, f)| f);
        findings.iter().filter(|f| f.severity == severity).collect()
    }
}

/// The report as text. It never calls the invoice valid while there are rules that are not
/// checked, and names the ones that were.
impl fmt::Display for Report {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let invoice = match &self.result {
            Ok((invoice, _)) => invoice,
            Err(e) => return writeln!(f, "The file cannot be read as an e-invoice: {e}"),
        };
        writeln!(f, "Invoice {} ({})", invoice.number, invoice.format)?;
        let (errors, warnings) = (self.of(Severity::Fatal), self.of(Severity::Warning));
        for finding in &errors {
            writeln!(f, "error    {}  {}", finding.rule, finding.message)?;
        }
        for finding in &warnings {
            writeln!(f, "warning  {}  {}", finding.rule, finding.message)?;
        }
        match errors.len() {
            0 => writeln!(f, "No errors found.")?,
            1 => writeln!(f, "1 error found.")?,
            n => writeln!(f, "{n} errors found.")?,
        }
        let rules: Vec<&str> = obop_edi::rules().collect();
        writeln!(f, "Rules checked: {}.", rules.join(", "))?;
        writeln!(f, "The other rules of EN 16931 are not checked yet.")
    }
}
