//! The translatable slots of a module, label templates and completeness checks (D52).

use crate::Module;
use crate::labels::{Entry, Translations, filter_key};

/// What kind of text a slot holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SlotKind {
    ModuleName,
    ModuleDescription,
    /// The one-line card text of the module (`summary` under the module).
    ModuleSummary,
    ModelName,
    /// The name of several records (`plural` under the model, D95).
    ModelPlural,
    ModelDescription,
    FieldLabel,
    FieldDescription,
    OptionLabel,
    ActionLabel,
    ActionDescription,
    /// The message of an assertion with a key (`assert.<key>` under the action).
    AssertMessage,
    /// The message of the model's guard (D77): the lock banner (`guard` under the model).
    GuardMessage,
    /// The message of a model rule (D88, `rule.<key>` under the model; the key is in `option`).
    RuleMessage,
    /// The label of a form section (`section.<key>` under the model, the key in `option`; R17).
    SectionLabel,
    /// The question asked before an action runs (`confirm` under the action; R17).
    ActionConfirm,
    /// The note shown after an action ran (`done` under the action; R17).
    ActionDone,
    /// The label of a quick filter the package declares (`filter.<key>` under the model, the key
    /// in `option`; U68).
    FilterLabel,
}

/// One thing a translator fills in, with its English source text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Slot {
    pub kind: SlotKind,
    pub model: String,
    /// Field or action name; empty for the module and model slots.
    pub item: String,
    /// The option value, for `OptionLabel`; the assertion key, for `AssertMessage`.
    pub option: String,
    /// What the interface shows without a translation.
    pub english: String,
}

/// "expected_revenue_minor" -> "Expected revenue": the English label the client derives from a
/// technical name (kept in step with `label` in `web/apps/backoffice/src/format.ts`).
pub fn humanise(name: &str) -> String {
    let s = name.strip_suffix("_minor").unwrap_or(name);
    let s = s.strip_suffix("_id").unwrap_or(s);
    capitalise(&s.replace('_', " "))
}

fn capitalise(s: &str) -> String {
    let mut c = s.chars();
    c.next()
        .map(|f| f.to_uppercase().collect::<String>() + c.as_str())
        .unwrap_or_default()
}

/// The plural the back office derives from an English name (`englishPlural` in labels.ts).
fn english_plural(name: &str) -> String {
    let lower = name.to_ascii_lowercase();
    let vowel_y = ["ay", "ey", "iy", "oy", "uy"]
        .iter()
        .any(|e| lower.ends_with(e));
    match lower.strip_suffix('y') {
        Some(_) if !vowel_y => format!("{}ies", &name[..name.len() - 1]),
        _ if ["s", "x", "z", "ch", "sh"]
            .iter()
            .any(|e| lower.ends_with(e)) =>
        {
            format!("{name}es")
        }
        _ => format!("{name}s"),
    }
}

/// Every translatable text of `module`, in document order.
pub fn slots(module: &Module) -> Vec<Slot> {
    let mut v = Vec::new();
    let mut push = |kind, model: &str, item: &str, option: &str, english: &str| {
        v.push(Slot {
            kind,
            model: model.into(),
            item: item.into(),
            option: option.into(),
            english: english.into(),
        })
    };
    push(SlotKind::ModuleName, "", "", "", &module.name);
    if !module.description.is_empty() {
        push(SlotKind::ModuleDescription, "", "", "", &module.description);
    }
    if !module.meta.summary.is_empty() {
        push(SlotKind::ModuleSummary, "", "", "", &module.meta.summary);
    }
    for m in &module.models {
        let own = m
            .name
            .strip_prefix(&format!("{}_", module.id))
            .unwrap_or(m.name);
        push(SlotKind::ModelName, m.name, "", "", &humanise(own));
        // The English plural: the module's own, else derived from its name.
        let english = module.translations.models.get(m.name);
        let plural = english.and_then(|t| t.plurals.get("en")).cloned();
        let plural = plural.unwrap_or_else(|| {
            let name = english.and_then(|t| t.entry.labels.get("en")).cloned();
            english_plural(&name.unwrap_or_else(|| humanise(own)))
        });
        push(SlotKind::ModelPlural, m.name, "", "", &plural);
        push(SlotKind::ModelDescription, m.name, "", "", m.description);
        if let Some(message) = m.ext.guard.as_ref().and_then(|g| g.message) {
            push(SlotKind::GuardMessage, m.name, "", "", message);
        }
        for key in m.rule_keys() {
            if let Some(message) = m.rule_message(key) {
                push(SlotKind::RuleMessage, m.name, "", key, message);
            }
        }
        for sec in m.ui().map(|u| u.sections.as_slice()).unwrap_or_default() {
            push(
                SlotKind::SectionLabel,
                m.name,
                "",
                &filter_key(&sec.label),
                &sec.label,
            );
        }
        for fl in m.ui().map(|u| u.filters.as_slice()).unwrap_or_default() {
            push(
                SlotKind::FilterLabel,
                m.name,
                "",
                &filter_key(&fl.label),
                &fl.label,
            );
        }
        for f in &m.fields {
            push(SlotKind::FieldLabel, m.name, f.name, "", &humanise(f.name));
            push(
                SlotKind::FieldDescription,
                m.name,
                f.name,
                "",
                f.description,
            );
            for o in f.kind.options() {
                push(
                    SlotKind::OptionLabel,
                    m.name,
                    f.name,
                    o,
                    &capitalise(&o.replace('_', " ")),
                );
            }
        }
        for c in &m.commands {
            push(SlotKind::ActionLabel, m.name, c.name, "", &humanise(c.name));
            push(
                SlotKind::ActionDescription,
                m.name,
                c.name,
                "",
                c.description,
            );
            // An assertion is translatable when it has a key to find the text by and a message
            // of its own to translate.
            // Before the assertions: they open tables of their own under the action.
            if let Some(u) = &c.ui {
                if let Some(q) = &u.confirm {
                    push(SlotKind::ActionConfirm, m.name, c.name, "", q);
                }
                if let Some(d) = &u.done {
                    push(SlotKind::ActionDone, m.name, c.name, "", d);
                }
            }
            for a in &c.asserts {
                if let (Some(key), Some(message)) = (&a.key, &a.message) {
                    push(SlotKind::AssertMessage, m.name, c.name, key, message);
                }
            }
        }
    }
    v
}

impl Slot {
    /// The text in `t` for `lang`, if any.
    pub fn get<'a>(&self, t: &'a Translations, lang: &str) -> Option<&'a str> {
        let pick =
            |e: &'a Entry, labels: bool| if labels { &e.labels } else { &e.descriptions }.get(lang);
        let model = t.models.get(&self.model);
        let field = model.and_then(|m| m.fields.get(&self.item));
        let action = model.and_then(|m| m.actions.get(&self.item));
        match self.kind {
            SlotKind::ModuleName => pick(&t.module, true),
            SlotKind::ModuleDescription => pick(&t.module, false),
            SlotKind::ModuleSummary => t.summaries.get(lang),
            SlotKind::ModelName => model.and_then(|m| pick(&m.entry, true)),
            SlotKind::ModelPlural => model.and_then(|m| m.plurals.get(lang)),
            SlotKind::ModelDescription => model.and_then(|m| pick(&m.entry, false)),
            SlotKind::FieldLabel => field.and_then(|f| pick(&f.entry, true)),
            SlotKind::FieldDescription => field.and_then(|f| pick(&f.entry, false)),
            SlotKind::OptionLabel => field
                .and_then(|f| f.options.get(&self.option))
                .and_then(|o| o.get(lang)),
            SlotKind::ActionLabel => action.and_then(|a| pick(a, true)),
            SlotKind::ActionDescription => action.and_then(|a| pick(a, false)),
            SlotKind::AssertMessage => {
                return t.assertion_message(&self.model, &self.item, &self.option, lang);
            }
            SlotKind::GuardMessage => return t.guard_message(&self.model, lang),
            SlotKind::RuleMessage => return t.rule_message(&self.model, &self.option, lang),
            SlotKind::SectionLabel => model
                .and_then(|m| m.sections.get(&self.option))
                .and_then(|x| x.get(lang)),
            SlotKind::FilterLabel => model
                .and_then(|m| m.filters.get(&self.option))
                .and_then(|x| x.get(lang)),
            SlotKind::ActionConfirm => model
                .and_then(|m| m.confirms.get(&self.item))
                .and_then(|x| x.get(lang)),
            SlotKind::ActionDone => model
                .and_then(|m| m.dones.get(&self.item))
                .and_then(|x| x.get(lang)),
        }
        .map(String::as_str)
    }

    /// A human path for messages: `fleet_vehicle.fuel.option.petrol`.
    pub fn path(&self) -> String {
        if self.kind == SlotKind::GuardMessage {
            return format!("{}.guard.message", self.model);
        }
        if self.kind == SlotKind::RuleMessage {
            return format!("{}.rule.{}.message", self.model, self.option);
        }
        if self.kind == SlotKind::SectionLabel {
            return format!("{}.section.{}.label", self.model, self.option);
        }
        if self.kind == SlotKind::FilterLabel {
            return format!("{}.filter.{}.label", self.model, self.option);
        }
        if self.kind == SlotKind::AssertMessage {
            return format!(
                "{}.{}.assert.{}.message",
                self.model, self.item, self.option
            );
        }
        let k = match self.kind {
            SlotKind::ModuleName => "module.name",
            SlotKind::ModuleDescription => "module.description",
            SlotKind::ModuleSummary => "module.summary",
            SlotKind::ModelName => "name",
            SlotKind::ModelPlural => "plural",
            SlotKind::ModelDescription => "description",
            SlotKind::FieldLabel => "label",
            SlotKind::FieldDescription => "description",
            SlotKind::OptionLabel => "option",
            SlotKind::ActionLabel => "label",
            SlotKind::ActionDescription => "description",
            SlotKind::AssertMessage | SlotKind::GuardMessage | SlotKind::RuleMessage => "message",
            SlotKind::SectionLabel | SlotKind::FilterLabel => "label",
            SlotKind::ActionConfirm => "confirm",
            SlotKind::ActionDone => "done",
        };
        let mut parts: Vec<&str> = [&self.model, &self.item, &self.option]
            .into_iter()
            .filter(|x| !x.is_empty())
            .map(String::as_str)
            .collect();
        parts.push(k);
        parts.join(".")
    }
}

/// The slots of `module` that `t` leaves empty or identical to the English source in `lang`,
/// except texts in `allow` (proper nouns and international words that read the same).
pub fn incomplete(module: &Module, t: &Translations, lang: &str, allow: &[String]) -> Vec<String> {
    slots(module)
        .into_iter()
        .filter_map(|s| match s.get(t, lang) {
            None => Some(format!("{} ({lang}): missing", s.path())),
            Some(v) if v == s.english && !allow.iter().any(|a| a == v) => {
                Some(format!("{} ({lang}): identical to English {v:?}", s.path()))
            }
            _ => None,
        })
        .collect()
}

fn toml_str(s: &str) -> String {
    let mut o = String::from('"');
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            c if c.is_control() => o.push_str(&format!("\\u{:04X}", c as u32)),
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

fn toml_key(k: &str) -> String {
    if !k.is_empty()
        && k.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        k.to_string()
    } else {
        toml_str(k)
    }
}

/// A complete label document for `lang`, every value the English source: a translator replaces
/// the values and the file is done (`obop modules labels`).
pub fn template(module: &Module, lang: &str) -> String {
    let mut out = String::new();
    let mut last = String::new();
    for s in slots(module) {
        let model = toml_key(&s.model);
        let item = toml_key(&s.item);
        let (table, key) = match s.kind {
            SlotKind::ModuleName => (format!("labels.{lang}.module"), "name"),
            SlotKind::ModuleDescription => (format!("labels.{lang}.module"), "description"),
            SlotKind::ModuleSummary => (format!("labels.{lang}.module"), "summary"),
            SlotKind::ModelName => (format!("labels.{lang}.model.{model}"), "name"),
            SlotKind::ModelPlural => (format!("labels.{lang}.model.{model}"), "plural"),
            SlotKind::ModelDescription => (format!("labels.{lang}.model.{model}"), "description"),
            SlotKind::FieldLabel => (format!("labels.{lang}.model.{model}.field.{item}"), "label"),
            SlotKind::FieldDescription => (
                format!("labels.{lang}.model.{model}.field.{item}"),
                "description",
            ),
            SlotKind::OptionLabel => (
                format!("labels.{lang}.model.{model}.field.{item}.options"),
                s.option.as_str(),
            ),
            SlotKind::ActionLabel => (
                format!("labels.{lang}.model.{model}.action.{item}"),
                "label",
            ),
            SlotKind::ActionDescription => (
                format!("labels.{lang}.model.{model}.action.{item}"),
                "description",
            ),
            SlotKind::GuardMessage => (format!("labels.{lang}.model.{model}.guard"), "message"),
            SlotKind::SectionLabel => (
                format!(
                    "labels.{lang}.model.{model}.section.{}",
                    toml_key(&s.option)
                ),
                "label",
            ),
            SlotKind::FilterLabel => (
                format!("labels.{lang}.model.{model}.filter.{}", toml_key(&s.option)),
                "label",
            ),
            SlotKind::ActionConfirm => (
                format!("labels.{lang}.model.{model}.action.{item}"),
                "confirm",
            ),
            SlotKind::ActionDone => (format!("labels.{lang}.model.{model}.action.{item}"), "done"),
            SlotKind::RuleMessage => (
                format!("labels.{lang}.model.{model}.rule.{}", toml_key(&s.option)),
                "message",
            ),
            SlotKind::AssertMessage => (
                format!(
                    "labels.{lang}.model.{model}.action.{item}.assert.{}",
                    toml_key(&s.option)
                ),
                "message",
            ),
        };
        if table != last {
            if !out.is_empty() {
                out.push('\n');
            }
            out.push_str(&format!("[{table}]\n"));
            last = table;
        }
        out.push_str(&format!("{} = {}\n", toml_key(key), toml_str(&s.english)));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::labels::{Shape, Translations, check_labels};
    use crate::{CommandDef, FieldDef, ModelDef};
    use obop_types::DataClass;

    fn module() -> Module {
        Module {
            id: "shop".into(),
            name: "Shop".into(),
            description: "Sells things".into(),
            models: vec![ModelDef {
                name: "shop_item",
                description: "Something for sale",
                read_group: "shop.user",
                write_group: "shop.user",
                access: None,
                fields: vec![
                    FieldDef::new("title", "What it is", DataClass::None, false, "shop.user"),
                    FieldDef::new("state", "Where it is", DataClass::None, false, "shop.user")
                        .select(&["on_sale", "sold"]),
                ],
                commands: vec![
                    CommandDef::new("sell", "Mark as sold", "shop.user").transition(
                        "state",
                        Some("on_sale"),
                        "sold",
                    ),
                ],
                ext: Default::default(),
            }],
            ..Default::default()
        }
    }

    #[test]
    fn the_template_parses_checks_and_is_all_english() {
        let m = module();
        let t = template(&m, "de");
        assert!(
            t.contains("[labels.de.model.shop_item.field.state.options]\non_sale = \"On sale\"")
        );
        let labels = Translations::parse_labels(&t).unwrap();
        check_labels(&labels, &Shape::of(&m)).unwrap();
        let tr = Translations::from_labels(&labels);
        let missing = incomplete(&m, &tr, "de", &[]);
        assert_eq!(
            missing.len(),
            slots(&m).len(),
            "every slot is still English"
        );
        assert!(incomplete(&m, &tr, "fr", &[])[0].contains("missing"));
        let allow = vec!["Shop".to_string()];
        assert_eq!(incomplete(&m, &tr, "de", &allow).len(), missing.len() - 1);
    }

    /// A module whose `sell` action has three assertions: one with a key and a message, one with
    /// a message but no key, one with a key but no message.
    fn module_with_assertions() -> Module {
        let mut m = module();
        let sell = m.models[0].commands[0].clone();
        m.models[0].commands[0] = sell
            .assertion_keyed(
                "state == \"on_sale\"",
                "Only an item on sale can be sold",
                "on_sale_only",
            )
            .assertion_msg("title != \"\"", "Give it a title")
            .assertion("is_set(title)");
        m.models[0].commands[0].asserts[2].key = Some("bare".into());
        m
    }

    #[test]
    fn a_keyed_assertion_with_a_message_is_a_slot_of_the_template_and_of_completeness() {
        let m = module_with_assertions();
        let slot = slots(&m)
            .into_iter()
            .find(|s| s.kind == SlotKind::AssertMessage)
            .expect("the keyed assertion has a slot");
        assert_eq!(
            (
                slot.model.as_str(),
                slot.item.as_str(),
                slot.option.as_str()
            ),
            ("shop_item", "sell", "on_sale_only")
        );
        assert_eq!(slot.english, "Only an item on sale can be sold");
        assert_eq!(slot.path(), "shop_item.sell.assert.on_sale_only.message");
        // Only that one: with no key, or no message, there is nothing to find or to translate.
        assert_eq!(
            slots(&m)
                .iter()
                .filter(|s| s.kind == SlotKind::AssertMessage)
                .count(),
            1
        );

        let t = template(&m, "sv");
        assert!(
            t.contains(
                "[labels.sv.model.shop_item.action.sell.assert.on_sale_only]\nmessage = \"Only an item on sale can be sold\"\n"
            ),
            "{t}"
        );
        let labels = Translations::parse_labels(&t).unwrap();
        check_labels(&labels, &Shape::of(&m)).unwrap();
        // Untranslated, the message is reported as identical to English; translated, it is not.
        let tr = Translations::from_labels(&labels);
        assert!(
            incomplete(&m, &tr, "sv", &[])
                .iter()
                .any(|p| p.contains("shop_item.sell.assert.on_sale_only.message (sv): identical"))
        );
        let done = t.replace(
            "Only an item on sale can be sold",
            "Bara en vara till salu kan saljas",
        );
        let tr = Translations::from_labels(&Translations::parse_labels(&done).unwrap());
        assert!(
            !incomplete(&m, &tr, "sv", &[])
                .iter()
                .any(|p| p.contains("assert")),
            "{:?}",
            incomplete(&m, &tr, "sv", &[])
        );
        assert_eq!(
            tr.assertion_message("shop_item", "sell", "on_sale_only", "sv"),
            Some("Bara en vara till salu kan saljas")
        );
        assert_eq!(
            tr.assertion_message("shop_item", "sell", "on_sale_only", "de"),
            None
        );
        // A language that has no table at all reports the message as missing.
        let none = Translations::default();
        assert!(
            incomplete(&m, &none, "fi", &[])
                .iter()
                .any(|p| p.contains("shop_item.sell.assert.on_sale_only.message (fi): missing"))
        );
    }

    #[test]
    fn the_template_escapes_what_a_toml_string_cannot_hold() {
        let mut m = module();
        let sell = m.models[0].commands[0].clone();
        m.models[0].commands[0] =
            sell.assertion_keyed("is_set(title)", "Line one\nTab\there \"q\" \\", "k");
        let t = template(&m, "sv");
        let labels = Translations::parse_labels(&t).expect("the template parses");
        let tr = Translations::from_labels(&labels);
        assert_eq!(
            tr.assertion_message("shop_item", "sell", "k", "sv"),
            Some("Line one\nTab\there \"q\" \\")
        );
    }

    #[test]
    fn translated_attaches_checked_documents_and_panics_on_a_typo() {
        let doc = "[labels.de.model.shop_item]\nname = \"Artikel\"\n[labels.fi.module]\nname = \"Kauppa\"";
        let m = module().translated(&[doc]);
        assert_eq!(
            m.translations.models["shop_item"].entry.labels["de"],
            "Artikel"
        );
        assert_eq!(m.translations.module.labels["fi"], "Kauppa");
        let bad = std::panic::catch_unwind(|| {
            module().translated(&["[labels.de.model.shop_itemm]\nname = \"x\""])
        });
        assert!(bad.is_err());
    }

    /// U68: a quick filter the package declares is a slot, so `--complete` asks for its label.
    #[test]
    fn a_declared_filter_is_a_slot_of_the_template_and_of_completeness() {
        let mut m = module();
        let model = m.models.remove(0).with_ui(crate::ModelUi {
            filters: vec![crate::ui::UiFilter {
                label: "On sale".into(),
                filter: crate::Filter::parse("state = \"on_sale\"").unwrap(),
            }],
            ..Default::default()
        });
        m.models.push(model);
        let slot = slots(&m)
            .into_iter()
            .find(|s| s.kind == SlotKind::FilterLabel)
            .expect("the filter has a slot");
        assert_eq!(slot.option, "on_sale");
        assert_eq!(slot.english, "On sale");
        assert_eq!(slot.path(), "shop_item.filter.on_sale.label");
        let t = template(&m, "de");
        assert!(
            t.contains("[labels.de.model.shop_item.filter.on_sale]\nlabel = \"On sale\"\n"),
            "{t}"
        );
        let labels = Translations::parse_labels(&t).unwrap();
        check_labels(&labels, &Shape::of(&m)).unwrap();
        let tr = Translations::from_labels(&labels);
        assert!(
            incomplete(&m, &tr, "de", &[])
                .iter()
                .any(|p| p
                    == "shop_item.filter.on_sale.label (de): identical to English \"On sale\"")
        );
        assert!(
            incomplete(&m, &Translations::default(), "de", &[])
                .iter()
                .any(|p| p == "shop_item.filter.on_sale.label (de): missing")
        );
        let done = t.replace("label = \"On sale\"", "label = \"Im Angebot\"");
        let tr = Translations::from_labels(&Translations::parse_labels(&done).unwrap());
        assert!(
            !incomplete(&m, &tr, "de", &[])
                .iter()
                .any(|p| p.contains("filter"))
        );
        assert_eq!(slot.get(&tr, "de"), Some("Im Angebot"));
    }

    #[test]
    fn humanise_matches_the_client() {
        assert_eq!(humanise("expected_revenue_minor"), "Expected revenue");
        assert_eq!(humanise("party_id"), "Party");
        assert_eq!(humanise("return_to_pool"), "Return to pool");
    }
}
