//! An app with a small invented ledger: nothing here is a real chart or rate.

use obop::app::App;
use obop_commands::{ADMIN_GROUP, CallError, Principal, Surface, Value, Vault};
use obop_pkg::{Bundled, Marketplace};
use serde_json::{Value as J, json};
use std::sync::Arc;

/// 2026-09-14, for every test: nothing depends on the day the tests run.
pub const SEPTEMBER_2026: i64 = 1_789_400_000;

pub type Row = serde_json::Map<String, J>;

pub fn admin() -> Principal {
    Principal::user("root", &[ADMIN_GROUP])
}

pub struct Shop {
    pub app: App,
}

impl Shop {
    /// An app without the accounting package.
    pub fn bare() -> Shop {
        let app = App::new();
        app.dispatcher.set_clock(Arc::new(|| SEPTEMBER_2026));
        Shop { app }
    }

    /// An app with the accounting package and a ledger: accounts 1510 (receivable), 1940
    /// (bank), 2611 (VAT) and 3001 (sales), a 25 % sales tax, the sales journal `S`, the bank
    /// journal `BNK` and the customer Acme AB.
    pub fn ledger() -> Shop {
        let shop = Shop::bare();
        shop.install("accounting");
        for (code, t) in [
            ("1510", "asset_receivable"),
            ("1940", "asset_cash"),
            ("3001", "income"),
            ("2611", "liability_current"),
        ] {
            shop.create(
                "accounting_account",
                json!({"code": code, "name": format!("Test {code}"), "account_type": t}),
            );
        }
        let vat = shop.id_by("accounting_account", "code", "2611");
        shop.create(
            "accounting_tax",
            json!({"name": "Test tax", "rate_bp": 2500, "scope": "sales", "tax_account_id": vat}),
        );
        shop.create(
            "accounting_journal",
            json!({"name": "Sales", "code": "S", "kind": "sale"}),
        );
        let bank = shop.id_by("accounting_account", "code", "1940");
        shop.create(
            "accounting_journal",
            json!({"name": "Bank", "code": "BNK", "kind": "bank", "default_account_id": bank}),
        );
        shop.create("party", json!({"name": "Acme AB"}));
        shop
    }

    pub fn install(&self, package: &str) {
        self.app
            .installer
            .install(&Bundled.fetch(package).unwrap(), "marketplace", "test")
            .unwrap();
    }

    /// Book invoices when they are posted, with the ledger of [`Shop::ledger`].
    pub fn book_on_post(&self) {
        let of = |model: &str, field: &str, v: &str| self.id_by(model, field, v);
        self.ok(
            "invoice_posting_setting.update",
            json!({
                "book_on_post": true,
                "journal": of("accounting_journal", "code", "S"),
                "receivable_account": of("accounting_account", "code", "1510"),
                "revenue_account": of("accounting_account", "code", "3001"),
                "tax": of("accounting_tax", "name", "Test tax"),
            }),
        );
    }

    pub fn call_as(&self, p: &Principal, id: &str, input: J) -> Result<J, CallError> {
        self.app
            .dispatcher
            .call(
                Surface::Rest,
                p,
                &mut Vault::new(),
                id,
                &Value::from_json(&input),
            )
            .map(|r| r.value.to_json())
    }

    pub fn call(&self, id: &str, input: J) -> Result<J, CallError> {
        self.call_as(&admin(), id, input)
    }

    pub fn ok(&self, id: &str, input: J) -> J {
        self.call(id, input.clone())
            .unwrap_or_else(|e| panic!("{id} {input}: {e:?}"))
    }

    /// The words of a refusal by a handler or a guard.
    pub fn refusal(&self, id: &str, input: J) -> String {
        match self.call(id, input) {
            Err(CallError::Handler(m)) => m,
            other => panic!("{id}: expected a refusal in words, got {other:?}"),
        }
    }

    pub fn create(&self, model: &str, input: J) -> String {
        self.ok(&format!("{model}.create"), input)["id"]
            .as_str()
            .unwrap()
            .to_string()
    }

    pub fn rows(&self, model: &str) -> Vec<(String, Row)> {
        self.app
            .store
            .backend()
            .list(model)
            .unwrap_or_default()
            .into_iter()
            .map(|(id, f)| (id, f.into_iter().collect()))
            .collect()
    }

    pub fn row(&self, model: &str, id: &str) -> Row {
        self.rows(model)
            .into_iter()
            .find(|(i, _)| i == id)
            .unwrap_or_else(|| panic!("no {model} {id}"))
            .1
    }

    pub fn id_by(&self, model: &str, field: &str, v: &str) -> String {
        self.rows(model)
            .into_iter()
            .find(|(_, r)| r.get(field) == Some(&json!(v)))
            .unwrap_or_else(|| panic!("no {model} with {field} {v}"))
            .0
    }

    pub fn party(&self) -> String {
        self.id_by("party", "name", "Acme AB")
    }

    /// A draft invoice to Acme AB with one line of each price, in `currency` when given.
    pub fn invoice(&self, currency: Option<&str>, prices: &[i64]) -> String {
        let mut input = json!({"party_id": self.party()});
        if let Some(c) = currency {
            input["currency"] = json!(c);
        }
        let inv = self.create("invoice", input);
        for (n, p) in prices.iter().enumerate() {
            self.create(
                "invoice_line",
                json!({"invoice_id": inv, "description": format!("Item {n}"), "quantity": 1,
                       "unit_price_minor": p}),
            );
        }
        inv
    }

    pub fn state(&self, model: &str, id: &str) -> String {
        self.row(model, id)["state"].as_str().unwrap().to_string()
    }
}

impl Shop {
    /// Book a posted invoice to the ledger of [`Shop::ledger`].
    pub fn book(&self, invoice: &str) -> J {
        self.ok(
            "invoice_posting.create_move",
            json!({"invoice": invoice, "journal": "S", "receivable_account": "1510",
                   "revenue_account": "3001", "tax": "Test tax"}),
        )
    }

    /// The entry of a booked invoice.
    pub fn entry_of(&self, invoice: &str) -> String {
        self.ok("invoice_posting.get", json!({"invoice": invoice}))["move_id"]
            .as_str()
            .unwrap()
            .to_string()
    }

    /// Post the entry `id`.
    pub fn post(&self, id: &str) {
        self.ok("accounting_move.post", json!({"id": id}));
    }

    /// Reverse the posted entry `id` and return the draft of its opposite entry.
    pub fn reverse(&self, id: &str) -> String {
        self.ok("accounting_move.reverse", json!({"id": id}));
        let number = self.row("accounting_move", id)["number"].clone();
        self.rows("accounting_move")
            .into_iter()
            .find(|(_, m)| m.get("reference") == Some(&number))
            .expect("the opposite entry")
            .0
    }

    /// The line of the entry `mid` on the account with `code`.
    pub fn item(&self, mid: &str, code: &str) -> String {
        let account = json!(self.id_by("accounting_account", "code", code));
        self.rows("accounting_move_line")
            .into_iter()
            .find(|(_, l)| l["move_id"] == json!(mid) && l["account_id"] == account)
            .unwrap_or_else(|| panic!("no line on {code} in {mid}"))
            .0
    }

    /// The account codes of the lines of an entry, with their debit and credit.
    pub fn sides(&self, mid: &str) -> Vec<(String, i64, i64)> {
        let mut out: Vec<_> = self
            .rows("accounting_move_line")
            .into_iter()
            .filter(|(_, l)| l["move_id"] == json!(mid))
            .map(|(_, l)| {
                let account = l["account_id"].as_str().unwrap().to_string();
                let code = self.row("accounting_account", &account)["code"]
                    .as_str()
                    .unwrap()
                    .to_string();
                let side = |k: &str| l.get(k).and_then(J::as_i64).unwrap_or(0);
                (code, side("debit"), side("credit"))
            })
            .collect();
        out.sort();
        out
    }

    /// An unmatched bank transaction of `amount` in the journal with `code`.
    pub fn bank_line(&self, journal: &str, amount: i64) -> String {
        let journal = self.id_by("accounting_journal", "code", journal);
        self.create(
            "accounting_bank_statement_line",
            json!({"journal_id": journal, "date": "2026-09-14", "label": "Invented payment",
                   "amount": amount, "state": "unmatched"}),
        )
    }
}
