//! Invoices, projects and tracked time as an OAS file holds them. Nothing here knows about obop
//! records. OAS files of different ages have different columns, so a missing column reads as its
//! default.

use crate::source::sha256_hex;
use rusqlite::Connection;
use std::collections::{BTreeMap, HashSet};

/// OAS stores a quantity in hundredths (`1.50` hours is 150).
pub const QUANTITY_SCALE: i64 = 100;

#[derive(Debug, Clone)]
pub struct Project {
    pub id: i64,
    pub name: String,
    pub client: String,
    pub archived: bool,
    /// Minor units per hour, when the project is billed by the hour.
    pub hourly: Option<i64>,
    /// A rate that is not an hourly one (a fixed price); obop has no field for it.
    pub fixed: bool,
    /// The fixed price in minor units, when one is set.
    pub price: Option<i64>,
    pub currency: String,
}

#[derive(Debug, Clone)]
pub struct Entry {
    pub id: i64,
    pub start_utc: String,
    /// Empty while the timer runs.
    pub end_utc: String,
    pub tz: String,
    pub activity: String,
    pub project: i64,
    pub message: String,
    pub created_by: String,
    pub deleted: bool,
    /// The invoice that billed it.
    pub invoice: Option<i64>,
}

impl Entry {
    /// What a person can change in OAS after the entry was logged.
    pub fn hash(&self) -> String {
        short_hash(&[
            &self.start_utc,
            &self.end_utc,
            &self.tz,
            &self.activity,
            &self.project.to_string(),
            &self.message,
        ])
    }
}

#[derive(Debug, Clone)]
pub struct InvoiceLine {
    pub description: String,
    /// In hundredths.
    pub quantity: i64,
    pub unit: String,
    pub unit_price: i64,
}

impl InvoiceLine {
    /// The amount OAS prints: rounded half up to a minor unit.
    pub fn net(&self) -> Result<i64, String> {
        let v = (i128::from(self.quantity) * i128::from(self.unit_price) + 50) / 100;
        i64::try_from(v).map_err(|_| "a line amount overflows".into())
    }
}

#[derive(Debug, Clone)]
pub struct Invoice {
    pub id: i64,
    pub series: String,
    pub number: Option<i64>,
    pub customer: i64,
    pub issued: bool,
    pub issue_date: String,
    pub due_date: String,
    pub service_date: String,
    pub currency: String,
    pub vat_rate: i64,
    pub notes: String,
    pub our_reference: String,
    pub your_reference: String,
    pub created_by: String,
    pub issued_by: String,
    pub issued_at: String,
    /// The customer's details as printed (JSON), saved by OAS when the invoice was issued.
    pub snapshot: String,
    /// The invoice this one credits. OAS stores the lines of a credit note as positive amounts.
    pub credits: Option<i64>,
    /// The ledger draft OAS proposed when it issued the invoice.
    pub ledger_draft: Option<i64>,
    pub lines: Vec<InvoiceLine>,
}

impl Invoice {
    /// The legal number, `F12`.
    pub fn label(&self) -> String {
        format!("{}{}", self.series, self.number.unwrap_or_default())
    }

    /// -1 for a credit note.
    pub fn sign(&self) -> i64 {
        if self.credits.is_some() { -1 } else { 1 }
    }

    /// The net amount with its sign.
    pub fn net(&self) -> Result<i64, String> {
        let mut n = 0i64;
        for l in &self.lines {
            n = n.checked_add(l.net()?).ok_or("the total overflows")?;
        }
        Ok(n * self.sign())
    }

    /// The VAT with its sign, rounded as OAS rounds it.
    pub fn vat(&self) -> Result<i64, String> {
        let net = i128::from(self.net()?.abs());
        let v = (net * i128::from(self.vat_rate) + 50) / 100;
        i64::try_from(v)
            .map(|v| v * self.sign())
            .map_err(|_| "the VAT overflows".into())
    }

    /// A detail of the customer as printed (`name`, `vat_number`), when a snapshot of the
    /// customer was saved and holds one.
    pub fn printed(&self, field: &str) -> Option<String> {
        let v: serde_json::Value = serde_json::from_str(&self.snapshot).ok()?;
        let text = v.get(field)?.as_str()?;
        (!text.is_empty()).then(|| text.to_string())
    }

    /// Everything that is fixed once the invoice is issued.
    pub fn hash(&self) -> String {
        let mut parts = vec![
            self.label(),
            self.customer.to_string(),
            self.issue_date.clone(),
            self.due_date.clone(),
            self.currency.clone(),
            self.vat_rate.to_string(),
        ];
        for l in &self.lines {
            parts.push(l.description.clone());
            parts.push(l.quantity.to_string());
            parts.push(l.unit_price.to_string());
        }
        short_hash(&parts.iter().map(String::as_str).collect::<Vec<_>>())
    }
}

/// A hash of the parts, unambiguous about where one ends.
fn short_hash(parts: &[&str]) -> String {
    let text = serde_json::to_string(parts).unwrap_or_default();
    sha256_hex(text.as_bytes())[..32].to_string()
}

#[derive(Debug, Default)]
pub struct Work {
    pub projects: Vec<Project>,
    pub entries: Vec<Entry>,
    pub invoices: Vec<Invoice>,
}

fn err<E: std::fmt::Display>(what: &'static str) -> impl Fn(E) -> String {
    move |e| format!("OAS file, {what}: {e}")
}

/// The columns of a table; empty when the file does not have it.
fn columns(conn: &Connection, table: &str) -> Result<HashSet<String>, String> {
    conn.prepare("SELECT name FROM pragma_table_info(?1)")
        .and_then(|mut s| s.query_map([table], |r| r.get(0))?.collect())
        .map_err(err("columns"))
}

/// `SELECT` list of `wanted` (column, SQL default). Every value is read as text or as a whole
/// number by the caller; a NULL reads as the default too.
fn select(have: &HashSet<String>, wanted: &[(&str, &str)]) -> String {
    wanted
        .iter()
        .map(|(c, d)| {
            if have.contains(*c) {
                format!("COALESCE({c}, {d})")
            } else {
                (*d).to_string()
            }
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// The pairs of a link table, first column to second.
fn links(
    conn: &Connection,
    table: &str,
    from: &str,
    to: &str,
) -> Result<BTreeMap<i64, i64>, String> {
    if columns(conn, table)?.is_empty() {
        return Ok(BTreeMap::new());
    }
    conn.prepare(&format!("SELECT {from}, {to} FROM {table}"))
        .and_then(|mut s| {
            s.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<Result<_, _>>()
        })
        .map_err(err("links"))
}

pub fn read(conn: &Connection) -> Result<Work, String> {
    let mut out = Work::default();
    let have = columns(conn, "project")?;
    if !have.is_empty() {
        let list = select(
            &have,
            &[
                ("id", "0"),
                ("name", "''"),
                ("client", "''"),
                ("archived", "0"),
                ("rate_type", "'none'"),
                ("rate", "0"),
                ("currency", "'SEK'"),
            ],
        );
        out.projects = conn
            .prepare(&format!("SELECT {list} FROM project ORDER BY id"))
            .and_then(|mut s| {
                s.query_map([], |r| {
                    let (kind, rate): (String, i64) = (r.get(4)?, r.get(5)?);
                    Ok(Project {
                        id: r.get(0)?,
                        name: r.get(1)?,
                        client: r.get(2)?,
                        archived: r.get::<_, i64>(3)? != 0,
                        hourly: (kind == "hourly" && rate > 0).then_some(rate),
                        fixed: kind == "fixed",
                        price: (kind == "fixed" && rate > 0).then_some(rate),
                        currency: r.get(6)?,
                    })
                })?
                .collect()
            })
            .map_err(err("project"))?;
    }
    let have = columns(conn, "time_entry")?;
    if !have.is_empty() {
        let billed = links(conn, "invoiced_entry", "entry_id", "invoice_id")?;
        let list = select(
            &have,
            &[
                ("id", "0"),
                ("start_utc", "''"),
                ("end_utc", "''"),
                ("tz", "'UTC'"),
                ("activity", "''"),
                ("project_id", "0"),
                ("message", "''"),
                ("created_by", "''"),
                ("deleted_at", "''"),
            ],
        );
        out.entries = conn
            .prepare(&format!("SELECT {list} FROM time_entry ORDER BY id"))
            .and_then(|mut s| {
                s.query_map([], |r| {
                    let id: i64 = r.get(0)?;
                    Ok(Entry {
                        id,
                        start_utc: r.get(1)?,
                        end_utc: r.get(2)?,
                        tz: r.get(3)?,
                        activity: r.get(4)?,
                        project: r.get(5)?,
                        message: r.get(6)?,
                        created_by: r.get(7)?,
                        deleted: !r.get::<_, String>(8)?.is_empty(),
                        invoice: billed.get(&id).copied(),
                    })
                })?
                .collect()
            })
            .map_err(err("time_entry"))?;
    }
    let have = columns(conn, "invoice")?;
    if have.is_empty() {
        return Ok(out);
    }
    let mut lines: BTreeMap<i64, Vec<InvoiceLine>> = BTreeMap::new();
    {
        let mut s = conn
            .prepare("SELECT invoice_id, description, quantity, unit, unit_price FROM invoice_line ORDER BY id")
            .map_err(err("invoice_line"))?;
        let rows = s
            .query_map([], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    InvoiceLine {
                        description: r.get(1)?,
                        quantity: r.get(2)?,
                        unit: r.get(3)?,
                        unit_price: r.get(4)?,
                    },
                ))
            })
            .map_err(err("invoice_line"))?;
        for row in rows {
            let (i, l) = row.map_err(err("invoice_line"))?;
            lines.entry(i).or_default().push(l);
        }
    }
    let credits = links(conn, "invoice_credit", "credit_id", "original_id")?;
    let mut snapshots: BTreeMap<i64, String> = BTreeMap::new();
    if !columns(conn, "invoice_customer")?.is_empty() {
        snapshots = conn
            .prepare("SELECT invoice_id, snapshot FROM invoice_customer")
            .and_then(|mut s| {
                s.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                    .collect::<Result<_, _>>()
            })
            .map_err(err("invoice_customer"))?;
    }
    let list = select(
        &have,
        &[
            ("id", "0"),
            ("series", "'F'"),
            ("number", "0"),
            ("customer_id", "0"),
            ("status", "'draft'"),
            ("issue_date", "''"),
            ("due_date", "''"),
            ("service_date", "''"),
            ("currency", "'SEK'"),
            ("vat_rate", "0"),
            ("notes", "''"),
            ("our_reference", "''"),
            ("your_reference", "''"),
            ("created_by", "''"),
            ("issued_by", "''"),
            ("issued_at", "''"),
            ("ledger_draft_id", "0"),
        ],
    );
    out.invoices = conn
        .prepare(&format!("SELECT {list} FROM invoice ORDER BY id"))
        .and_then(|mut s| {
            s.query_map([], |r| {
                let id: i64 = r.get(0)?;
                let number: i64 = r.get(2)?;
                let draft: i64 = r.get(16)?;
                Ok(Invoice {
                    id,
                    series: r.get(1)?,
                    number: (number > 0).then_some(number),
                    customer: r.get(3)?,
                    issued: r.get::<_, String>(4)? == "issued",
                    issue_date: r.get(5)?,
                    due_date: r.get(6)?,
                    service_date: r.get(7)?,
                    currency: r.get(8)?,
                    vat_rate: r.get(9)?,
                    notes: r.get(10)?,
                    our_reference: r.get(11)?,
                    your_reference: r.get(12)?,
                    created_by: r.get(13)?,
                    issued_by: r.get(14)?,
                    issued_at: r.get(15)?,
                    snapshot: snapshots.get(&id).cloned().unwrap_or_default(),
                    credits: credits.get(&id).copied(),
                    ledger_draft: (draft > 0).then_some(draft),
                    lines: lines.get(&id).cloned().unwrap_or_default(),
                })
            })?
            .collect()
        })
        .map_err(err("invoice"))?;
    Ok(out)
}
