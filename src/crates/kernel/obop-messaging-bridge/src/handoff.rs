//! Explicit optional native module handoff; no provider message body is ever fetched or copied.
use crate::{Provider, hash, key, strict_json, text};
use serde_json::{Value as J, json};
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Handoff {
    pub number: String,
    pub message: String,
    pub target: String,
    pub record: String,
    pub subject: String,
    pub summary: String,
    pub priority: String,
}
fn masked(s: &str) -> bool {
    s.starts_with("psn_") || s.starts_with("TKN_") || s == "[redacted]"
}
impl Handoff {
    pub fn stable(&self, p: Provider, account: &str) -> String {
        hash(&[p.id(), account, &self.message, &self.target])
    }
    pub fn digest(&self) -> String {
        hash(&[
            &self.number,
            &self.message,
            &self.target,
            &self.record,
            &self.subject,
            &self.summary,
            &self.priority,
        ])
    }
    pub fn helpdesk_payload(&self) -> Option<J> {
        if self.target != "helpdesk"
            || !text(&self.subject, 200)
            || masked(&self.subject)
            || masked(&self.summary)
            || !self.record.is_empty()
            || (!self.summary.is_empty() && !text(&self.summary, 2000))
            || !matches!(self.priority.as_str(), "low" | "normal" | "high" | "urgent")
        {
            return None;
        }
        let mut doc =
            json!({"subject":self.subject,"category":"question","priority":self.priority});
        if !self.summary.is_empty() {
            doc["description"] = json!(self.summary)
        }
        Some(doc)
    }
    pub fn crm_record(&self) -> Option<&str> {
        (self.target == "crm"
            && key(&self.record)
            && self.subject.is_empty()
            && self.summary.is_empty())
        .then_some(self.record.as_str())
    }
    pub fn receipt(&self, p: Provider, account: &str, record: &str, reference: &str) -> Option<J> {
        if !key(record) || !key(reference) || record.len() > 128 || reference.len() > 128 {
            return None;
        }
        Some(
            json!({"receipt_key":self.stable(p,account),"handoff_number":self.number,"source_message":self.message,"target_module":self.target,"target_record":record,"target_reference":reference}),
        )
    }
}
pub fn envelope(p: Provider, id: &str, body: &[u8]) -> Option<Handoff> {
    let d = strict_json(body)?;
    let model = p.model("handoff");
    if d["id"].as_str() != Some(id)
        || d["model"] != model
        || d["type"] != format!("{model}.approve")
    {
        return None;
    }
    let rows = d["records"].as_array()?;
    if rows.len() != 1 {
        return None;
    }
    let r = &rows[0];
    if r["state"] != "approved" {
        return None;
    }
    let h = Handoff {
        number: r["number"].as_str()?.into(),
        message: r["source_message"].as_str()?.into(),
        target: r["target_module"].as_str()?.into(),
        record: r["target_record"].as_str().unwrap_or("").into(),
        subject: r["subject"].as_str().unwrap_or("").into(),
        summary: r["summary"].as_str().unwrap_or("").into(),
        priority: r["priority"].as_str().unwrap_or("normal").into(),
    };
    if !key(&h.number)
        || !key(&h.message)
        || (h.helpdesk_payload().is_none() && h.crm_record().is_none())
    {
        return None;
    }
    Some(h)
}
/// Metadata is safe to inspect without reading any ticket or CRM content.
pub fn model_available(doc: &J, model: &str, create: bool) -> bool {
    match doc {
        J::Array(a) => a.iter().any(|d| model_available(d, model, create)),
        J::Object(o) => {
            (o.get("name").and_then(J::as_str) == Some(model)
                && o.contains_key("can_create")
                && (!create || o.get("can_create").and_then(J::as_bool) == Some(true)))
                || o.values().any(|d| model_available(d, model, create))
        }
        _ => false,
    }
}
