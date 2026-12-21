//! Operations shared by the system field contracts and transaction tests.

use crate::{Fields, J, Op};

pub(crate) fn f(v: J) -> Fields {
    v.as_object().cloned().expect("an object")
}

pub(crate) fn ins(m: &str, id: &str, v: J) -> Op {
    Op::Insert {
        model: m.into(),
        id: id.into(),
        fields: f(v),
    }
}

pub(crate) fn erase(m: &str, id: &str) -> Op {
    Op::EraseHistory {
        model: m.into(),
        id: id.into(),
    }
}
