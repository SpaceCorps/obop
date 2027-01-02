//! The hash of declarations: what a person accepted when a connection went live. Labels and
//! descriptions are not part of it. Every part carries its length, so two declarations cannot
//! run into one another, and the structs are taken apart in full, so a new field does not
//! compile until it is counted here.

use sha2::{Digest, Sha256};

use crate::body::{Constant, Field, Kind, Shape};
use crate::declare::{AmountRule, Declaration, Operation, Proof};
use crate::path::Call;

struct Canon(Sha256);

impl Canon {
    fn text(&mut self, text: &str) {
        self.number(text.len() as i128);
        self.0.update(text.as_bytes());
    }

    fn number(&mut self, number: i128) {
        self.0.update(number.to_le_bytes());
    }

    fn call(&mut self, call: &Call) {
        let Call {
            method,
            path,
            query,
        } = call;
        self.text(method.as_str());
        self.text(path);
        let mut query: Vec<&String> = query.iter().collect();
        query.sort();
        self.number(query.len() as i128);
        for name in query {
            self.text(name);
        }
    }

    /// Keys in an object have no order, so neither have they here.
    fn fields(&mut self, fields: &[Field]) {
        let mut fields: Vec<&Field> = fields.iter().collect();
        fields.sort_by(|a, b| a.name.cmp(&b.name));
        self.number(fields.len() as i128);
        for Field {
            name,
            required,
            shape,
        } in fields
        {
            self.text(name);
            self.number(i128::from(*required));
            self.shape(shape);
        }
    }

    fn shape(&mut self, shape: &Shape) {
        match shape {
            Shape::Value { kind, class } => {
                self.text("value");
                self.text(class.as_str());
                match kind {
                    Kind::Line { max_chars } => {
                        self.text("line");
                        self.number(*max_chars as i128);
                    }
                    Kind::Text { max_chars } => {
                        self.text("text");
                        self.number(*max_chars as i128);
                    }
                    Kind::Integer { min, max } => {
                        self.text("integer");
                        self.number(i128::from(*min));
                        self.number(i128::from(*max));
                    }
                    Kind::Decimal { decimals, min, max } => {
                        self.text("decimal");
                        self.number(i128::from(*decimals));
                        self.number(i128::from(*min));
                        self.number(i128::from(*max));
                    }
                    Kind::Boolean => self.text("boolean"),
                    Kind::Date => self.text("date"),
                    Kind::Code => self.text("code"),
                    Kind::Fixed(constant) => {
                        self.text("fixed");
                        match constant {
                            Constant::Boolean(value) => {
                                self.text("boolean");
                                self.number(i128::from(*value));
                            }
                            Constant::Number(value) => {
                                self.text("number");
                                self.number(i128::from(*value));
                            }
                            Constant::Word(value) => {
                                self.text("word");
                                self.text(value);
                            }
                        }
                    }
                }
            }
            Shape::Object(fields) => {
                self.text("object");
                self.fields(fields);
            }
            Shape::List {
                min_items,
                max_items,
                item,
            } => {
                self.text("list");
                self.number(*min_items as i128);
                self.number(*max_items as i128);
                self.shape(item);
            }
        }
    }

    fn operation(&mut self, operation: &Operation) {
        let Declaration {
            id,
            label: _,
            description: _,
            host,
            call,
            body,
            max_request,
            reads,
            proof,
            also_released,
            reconcile,
            amount,
        } = operation.declaration();
        self.text(id);
        self.text(host);
        self.call(call);
        self.fields(body);
        self.number(*max_request as i128);
        self.number(reads.len() as i128);
        for read in reads {
            self.call(read);
        }
        match proof {
            Proof::Status => self.text("status"),
            Proof::Id { field } => {
                self.text("id");
                self.text(field);
            }
        }
        let mut released = also_released.clone();
        released.sort_unstable();
        released.dedup();
        self.number(released.len() as i128);
        for status in released {
            self.number(i128::from(status));
        }
        self.call(reconcile);
        match amount {
            AmountRule::Free => self.text("free"),
            AmountRule::Rows {
                list,
                quantity,
                price,
                vat_percent,
            } => {
                self.text("rows");
                for name in [list, quantity, price, vat_percent] {
                    self.text(name);
                }
            }
            AmountRule::Read => self.text("read"),
        }
    }
}

/// The hash of a set of operations, whatever order they are listed in, as 64 hex digits.
pub fn set_hash(operations: &[&Operation]) -> String {
    let mut operations = operations.to_vec();
    operations.sort_by(|a, b| a.id().cmp(b.id()));
    let mut canon = Canon(Sha256::new());
    canon.text("obop-operation-1");
    canon.number(operations.len() as i128);
    for operation in operations {
        canon.operation(operation);
    }
    canon
        .0
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}
