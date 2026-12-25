//! Readonly copies that keep up with their source (D123, PROPOSED).
//!
//! A field with `readonly` and `fill_from = "ref.field"` holds nothing a person can type, so it is
//! derived data: the journal items of an entry carry the entry's status, and the type and reconcile
//! flag of their account. The unit writes such a copy itself, in the same transaction as the change
//! of its source, whoever makes the change and whatever they may see, and past the immutability
//! guard of D77: the lines of a posted entry are frozen for people, not for the books' own
//! bookkeeping. A `fill_from` that a person can edit stays what it was when the record was made.
//! Only a stored source of data class `none` is followed, so nothing is copied that a reader of the
//! record could not read at the source, and never the owner of `access.own`, which R12 moves by its
//! own rule (`hints::follow_owner`).

use obop_registry::ModelDef;
use obop_types::DataClass;
use std::sync::Arc;

/// A readonly field of `model` that copies `source` of the record of `target` that its ref `via`
/// points at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Kept {
    pub model: &'static str,
    pub field: &'static str,
    pub via: &'static str,
    pub target: &'static str,
    pub source: &'static str,
}

/// The copies `def` keeps.
pub(crate) fn copies_of(
    def: &ModelDef,
    look: &dyn Fn(&str) -> Option<Arc<ModelDef>>,
) -> Vec<Kept> {
    def.fields
        .iter()
        .filter_map(|fd| {
            let hints = fd.hints.as_ref().filter(|h| h.readonly)?;
            let path = hints.fill_from.as_ref()?;
            let via = path.via.as_deref()?;
            if def.access.as_ref().and_then(|a| a.own) == Some(fd.name) {
                return None;
            }
            let r = def.fields.iter().find(|x| x.name == via)?;
            let target = look(r.kind.target()?)?;
            let source = target.fields.iter().find(|x| x.name == path.field)?;
            (source.computed.is_none() && source.class == Some(DataClass::None)).then(|| Kept {
                model: def.name,
                field: fd.name,
                via: r.name,
                target: target.name,
                source: source.name,
            })
        })
        .collect()
}
