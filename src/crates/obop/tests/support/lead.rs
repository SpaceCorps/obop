use crate::app::App;

/// Makes `lead.update` a change of two atomic batches: when the update has stored its own, a
/// wrapper stores a second one through the same handler. An update that moved the stage and
/// edited another field was two batches by itself until the move and the edits became one unit
/// of work (D48, `engine::implied`); a wrapper, a handler written by hand and a connector still
/// meet a refusal between two batches, and the answer must still say which it was.
pub(crate) fn lead_update_in_two_batches(app: &App) {
    app.dispatcher.around(
        "lead.update",
        Box::new(|_, input, inner| {
            let out = inner(input)?;
            let mut second = input.clone();
            if let obop_commands::Value::Map(m) = &mut second {
                m.remove("contact_name");
                m.insert(
                    "contact_email".into(),
                    obop_commands::Value::text("second@example.test"),
                );
            }
            inner(&second)?;
            Ok(out)
        }),
    );
}
