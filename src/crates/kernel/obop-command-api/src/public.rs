//! Public model declarations and the checks applied when installing a package.

use obop_registry::{FieldKind, ModelDef};
use obop_types::DataClass;

/// What of a model anybody may read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublicRead {
    /// The `bool` or `select` field that decides whether a record is public.
    pub published_field: String,
    /// For a `select`: the option that means published. `None`: the field is a `bool` that must
    /// be true.
    pub published_value: Option<String>,
    /// For a `select`: an option meaning "was public, is retired for good" (answered with 410).
    pub gone_value: Option<String>,
    /// The only fields a public read returns.
    pub fields: Vec<String>,
    pub order_by: Option<String>,
    pub order_desc: bool,
}

/// What an anonymous visitor may create.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublicSubmit {
    /// The only fields a visitor may supply.
    pub fields: Vec<String>,
    /// Submissions per source (and, times 50, across all sources) per hour.
    pub rate_limit_per_hour: u32,
}

/// Read-back by an unguessable token: what the person who submitted a record may see of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublicReceipt {
    /// A `text` field of class `secret` holding the token (a root record), or `None` for a child.
    pub token_field: Option<String>,
    /// A `ref` to the parent model that has a token: the record is shown with its parent.
    pub parent_field: Option<String>,
    /// The fields shown. May include personal data the submitter gave, because only the holder
    /// of the token can see them.
    pub fields: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PublicSpec {
    pub model: String,
    pub read: Option<PublicRead>,
    pub submit: Option<PublicSubmit>,
    pub receipt: Option<PublicReceipt>,
    /// The server (never a visitor) may read every field of this model's records through
    /// `PublicApi::server_records`: for checks it must make itself, such as a discount code.
    /// Nothing about the model becomes public.
    pub server_read: bool,
    /// Integer fields the server may change atomically with an order
    /// (`PublicApi::submit_order`): stock, a code's use counter. Never a visitor.
    pub server_adjust: Vec<String>,
}

/// Classes a public form must never collect.
fn submit_class_ok(c: DataClass) -> bool {
    matches!(
        c,
        DataClass::None | DataClass::PublicDirectory | DataClass::Internal
    )
}

impl PublicSpec {
    /// The install gate for a public declaration (D41, D50): everything that becomes public is
    /// explicitly non-personal, and what a visitor can submit is not sensitive.
    pub fn check(&self, def: &ModelDef) -> Result<(), String> {
        let at = &self.model;
        let field = |n: &str| {
            def.fields
                .iter()
                .find(|f| f.name == n)
                .ok_or_else(|| format!("{at}.public: no field {n:?}"))
        };
        if self.read.is_none()
            && self.submit.is_none()
            && self.receipt.is_none()
            && !self.server_read
            && self.server_adjust.is_empty()
        {
            return Err(format!("{at}.public: declares nothing public"));
        }
        if def.ext.read_only && (self.submit.is_some() || !self.server_adjust.is_empty()) {
            return Err(format!(
                "{at}.public: a read-only model cannot take public submissions or server_adjust: an anonymous visitor would write it, and only its publisher may"
            ));
        }
        for n in &self.server_adjust {
            if !matches!(field(n)?.kind, FieldKind::Number) {
                return Err(format!(
                    "{at}.{n}: server_adjust fields must be numbers (counters)"
                ));
            }
        }
        if let Some(r) = &self.receipt {
            if r.fields.is_empty() {
                return Err(format!("{at}.public: a receipt needs receipt_fields"));
            }
            match (&r.token_field, &r.parent_field) {
                (Some(t), None) => {
                    let f = field(t)?;
                    if !matches!(f.kind, FieldKind::Text) || f.class != Some(DataClass::Secret) {
                        return Err(format!(
                            "{at}.{t}: a receipt token must be a text field of class secret"
                        ));
                    }
                }
                (None, Some(p)) => {
                    if !matches!(field(p)?.kind, FieldKind::Ref(_)) {
                        return Err(format!("{at}.{p}: receipt_parent must be a ref"));
                    }
                }
                _ => {
                    return Err(format!(
                        "{at}.public: a receipt has either receipt_token_field or receipt_parent"
                    ));
                }
            }
            for n in &r.fields {
                let f = field(n)?;
                if !f.class.is_some_and(submit_class_ok) {
                    return Err(format!(
                        "{at}.{n}: a receipt cannot show class {} data",
                        f.class.map_or("none", |c| c.as_str())
                    ));
                }
            }
        }
        if let Some(r) = &self.read {
            let pf = field(&r.published_field)?;
            match (&pf.kind, &r.published_value) {
                (FieldKind::Bool, None) => {}
                (FieldKind::Select(o), Some(v)) if o.contains(&v.as_str()) => {}
                (FieldKind::Bool, Some(_)) => {
                    return Err(format!(
                        "{at}.public: published_value is only for a select; {} is a bool",
                        pf.name
                    ));
                }
                (FieldKind::Select(_), _) => {
                    return Err(format!(
                        "{at}.public: published_value must be one of the options of {}",
                        pf.name
                    ));
                }
                _ => {
                    return Err(format!(
                        "{at}.public: published_field {} must be a bool or a select",
                        pf.name
                    ));
                }
            }
            if let Some(g) = &r.gone_value {
                let ok = matches!(&pf.kind, FieldKind::Select(o) if o.contains(&g.as_str()))
                    && Some(g) != r.published_value.as_ref();
                if !ok {
                    return Err(format!(
                        "{at}.public: gone_value must be another option of the select {}",
                        pf.name
                    ));
                }
            }
            if r.fields.is_empty() {
                return Err(format!("{at}.public: read = true needs `fields`"));
            }
            for n in &r.fields {
                let f = field(n)?;
                if !matches!(f.class, Some(DataClass::None | DataClass::PublicDirectory)) {
                    return Err(format!(
                        "{at}.{n}: only fields of class none or public_directory can be public"
                    ));
                }
                if f.personal_data {
                    return Err(format!(
                        "{at}.{n}: personal data can never be public{}",
                        if f.kind.is_blob() {
                            " (a photo of a person is personal data: mark the field personal_data and keep it private)"
                        } else {
                            ""
                        }
                    ));
                }
                if f.computed.is_some() {
                    return Err(format!(
                        "{at}.{n}: a computed field is not stored, so it cannot be public"
                    ));
                }
                if f.permission_group != def.read_group {
                    return Err(format!(
                        "{at}.{n}: a field restricted to {} cannot be public",
                        f.permission_group
                    ));
                }
            }
            if let Some(o) = &r.order_by {
                field(o)?;
            }
        }
        if let Some(s) = &self.submit {
            if s.fields.is_empty() {
                return Err(format!("{at}.public: submit = true needs `submit_fields`"));
            }
            if s.rate_limit_per_hour == 0 {
                return Err(format!(
                    "{at}.public: rate_limit_per_hour must be at least 1"
                ));
            }
            let governed = def.governed_fields();
            for n in &s.fields {
                let f = field(n)?;
                if governed.contains(&f.name) {
                    return Err(format!(
                        "{at}.{n}: a governed state field cannot be submitted; it starts at its first option"
                    ));
                }
                if f.computed.is_some() || f.sequence.is_some() {
                    return Err(format!(
                        "{at}.{n}: a computed or numbered field is the system's; a visitor cannot submit it"
                    ));
                }
                if !f.class.is_some_and(submit_class_ok) {
                    return Err(format!(
                        "{at}.{n}: a public form cannot collect class {} data",
                        f.class.map_or("none", |c| c.as_str())
                    ));
                }
                if f.kind.is_blob() {
                    return Err(format!(
                        "{at}.{n}: visitors cannot upload images or files (D60)"
                    ));
                }
            }
        }
        Ok(())
    }
}
