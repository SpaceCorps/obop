//! Days of leave are asked for and approved once (D127): `request` and `approve` of the `hr`
//! package's leave request refuse days that another request of the same employee holds, one that
//! is asked for or approved. A model rule may not read the dates, which are personal data (D88);
//! a server check may. It wraps the two actions, so it also holds for an `update` that moves the
//! state and for an approved plan.
//!
//! Asking compares only with the requests the caller can see, so that a refusal tells nobody of
//! leave they may not see; approving compares with every request. The refusal says only that the
//! days overlap: no dates, names or ids.

use obop_commands::{Actor, Dispatcher, Store, Value, locale};
use obop_registry::Access;
use obop_storage::{Backend, Fields};
use serde_json::Value as J;
use std::sync::Arc;

const MODEL: &str = "hr_leave_request";

/// The states in which a request holds its days. A draft (a withdrawn request is one), a refused
/// and a cancelled request hold none.
const HOLDING: [&str; 2] = ["requested", "approved"];

/// The refusal, in the language of the request (machine-drafted translations).
fn refusal_text(lang: Option<&str>) -> &'static str {
    match lang {
        Some("de") => {
            "Diese Tage überschneiden sich mit einem anderen Antrag, der gestellt oder genehmigt ist."
        }
        Some("fr") => "Ces jours chevauchent une autre demande, déjà envoyée ou approuvée.",
        Some("pl") => "Te dni pokrywają się z innym wnioskiem, złożonym lub zatwierdzonym.",
        Some("fi") => {
            "Nämä päivät menevät päällekkäin toisen pyynnön kanssa, joka on lähetetty tai hyväksytty."
        }
        Some("sv") => "De här dagarna överlappar en annan ansökan som är inskickad eller godkänd.",
        Some("es") => "Estos días se solapan con otra solicitud ya enviada o aprobada.",
        _ => "These days overlap another request that is asked for or approved.",
    }
}

fn text<'a>(rec: &'a Fields, key: &str) -> &'a str {
    rec.get(key).and_then(J::as_str).unwrap_or_default()
}

/// The first and last day of a request, when it has both (`YYYY-MM-DD`, so they compare as text).
fn days(rec: &Fields) -> Option<(&str, &str)> {
    let (from, to) = (text(rec, "start_on"), text(rec, "end_on"));
    (!from.is_empty() && !to.is_empty()).then_some((from, to))
}

/// Whether the record rules of the model let `actor` see `rec`.
fn sees(rules: Option<&Access>, actor: &Actor, rec: &Fields) -> bool {
    rules.is_none_or(|a| {
        actor.admin
            || a.see_all.iter().any(|g| actor.holds(g))
            || a.own
                .is_some_and(|f| !actor.id.is_empty() && text(rec, f) == actor.id)
    })
}

/// Refuse the request `id` when another request of its employee holds one of its days. With
/// `seen_by`, only what that caller can see is compared, and a request they cannot see is left to
/// the action, which answers as for one that is not there.
fn refuse_overlap(
    d: &Dispatcher,
    b: &dyn Backend,
    id: &str,
    seen_by: Option<&Actor>,
) -> Result<(), String> {
    let Some(request) = b.get(MODEL, id).map_err(|e| e.to_string())? else {
        return Ok(());
    };
    let rules = d.model_def(MODEL).and_then(|m| m.access);
    let seen = |rec: &Fields| seen_by.is_none_or(|a| sees(rules.as_ref(), a, rec));
    let employee = text(&request, "employee_id");
    let Some((from, to)) = days(&request) else {
        return Ok(());
    };
    if employee.is_empty() || !seen(&request) {
        return Ok(());
    }
    let others = b
        .find(MODEL, "employee_id", &J::from(employee))
        .map_err(|e| e.to_string())?;
    let taken = others.iter().any(|(other, rec)| {
        other != id
            && HOLDING.contains(&text(rec, "state"))
            && seen(rec)
            && days(rec).is_some_and(|(f, t)| from <= t && f <= to)
    });
    if taken {
        return Err(refusal_text(locale::language()).into());
    }
    Ok(())
}

fn id_of(input: &Value) -> String {
    match input {
        Value::Map(m) => match m.get("id") {
            Some(Value::Text(t)) => t.to_string(),
            _ => String::new(),
        },
        _ => String::new(),
    }
}

/// Put the check around `hr_leave_request.request` and `.approve`. The wrappers stay when the
/// `hr` package is installed or updated later.
pub fn register(d: &Arc<Dispatcher>, store: &Store) {
    for (command, own_view) in [
        ("hr_leave_request.request", true),
        ("hr_leave_request.approve", false),
    ] {
        let (b, weak) = (store.backend(), Arc::downgrade(d));
        d.around(
            command,
            Box::new(move |p, input, inner| {
                let d = weak.upgrade().ok_or("the dispatcher is gone")?;
                // Under the write lock, so that two requests for the same days cannot both pass.
                d.serialized(|| {
                    let seen_by = own_view.then(|| Actor::of(p));
                    refuse_overlap(&d, &*b, &id_of(input), seen_by.as_ref())?;
                    inner(input)
                })?
            }),
        );
    }
    // Also before an agent's plan is spent, so a refusal leaves it to be approved later.
    let (b, weak) = (store.backend(), Arc::downgrade(d));
    d.before_approve(
        "hr_leave_request.approve",
        Box::new(move |_, input| {
            let d = weak.upgrade().ok_or("the dispatcher is gone")?;
            refuse_overlap(&d, &*b, &id_of(input), None)
        }),
    );
}
