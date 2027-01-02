//! Sending one invoice. Nothing about the recipient or the words is an input: they come from
//! Wint's own mail options.

use serde_json::json;

use crate::draft::Found;
use crate::facts::{Code, Facts};
use crate::operations::invoice_send;
use crate::read::{Invoice, MailOptions};
use crate::stop::Stop;

/// What the binding and the local record say about the invoice to send.
#[derive(Debug, Clone)]
pub struct Expected {
    /// The Wint invoice the local record is bound to.
    pub invoice_id: u64,
    pub customer_id: u64,
    /// With VAT, in hundredths.
    pub total: i64,
    /// Wint's value for the local currency.
    pub currency: Code,
    pub reference: String,
    /// The recipient the local record expects, when it expects one. Wint's is not replaced by
    /// it: when they differ nothing is sent.
    pub recipient: Option<String>,
}

/// The request to send the invoice.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SendRequest {
    pub target: String,
    pub body: Vec<u8>,
}

pub fn send(
    expected: &Expected,
    invoice: &Invoice,
    mail: &MailOptions,
    facts: &Facts,
) -> Result<SendRequest, Stop> {
    let Some(not_sent) = &facts.not_sent else {
        return Err(Stop::Unconfirmed(
            "the status of an invoice that is not sent",
        ));
    };
    // Without it [`reconcile_send`] could never find that an unknown call had sent the invoice.
    if facts.sent.is_none() {
        return Err(Stop::Unconfirmed("the status of an invoice that is sent"));
    }
    let Some(email) = &facts.email else {
        return Err(Stop::Unconfirmed("the send method for e-mail"));
    };
    if invoice.id != expected.invoice_id {
        return Err(Stop::Differs("invoice"));
    }
    if invoice.customer_id != expected.customer_id {
        return Err(Stop::Differs("customer"));
    }
    if invoice.status != *not_sent {
        return Err(Stop::Differs("status"));
    }
    if invoice.total != expected.total {
        return Err(Stop::Differs("total"));
    }
    if invoice.currency.as_ref() != Some(&expected.currency) {
        return Err(Stop::Differs("currency"));
    }
    if !invoice
        .references
        .as_ref()
        .is_some_and(|references| references.contains(&expected.reference))
    {
        return Err(Stop::Differs("reference"));
    }
    if !is_one_address(&mail.to_address) {
        return Err(Stop::Unmapped("a recipient that is not one address"));
    }
    if expected
        .recipient
        .as_ref()
        .is_some_and(|recipient| !recipient.eq_ignore_ascii_case(&mail.to_address))
    {
        return Err(Stop::Differs("recipient"));
    }

    // A person confirms the words, so there must be words.
    if mail.subject.trim().is_empty() {
        return Err(Stop::Unmapped("an e-mail with no subject"));
    }
    if mail.message.trim().is_empty() {
        return Err(Stop::Unmapped("an e-mail with no text"));
    }

    let body = json!({
        "InvoiceSendMethod": email.value(),
        "MailOptions": {
            "To": {"Type": mail.to_type.value(), "Address": mail.to_address},
            "From": {
                "Type": mail.from_type.value(),
                "Name": mail.from_name,
                "Address": mail.from_address,
            },
            "Subject": mail.subject,
            "Message": mail.message,
            "Version": mail.version.value(),
        },
    });
    let operation = invoice_send(facts)?;
    let body = serde_json::to_vec(&body).map_err(|_| Stop::Unmapped("the body"))?;
    operation.check_body(&body)?;
    let id = expected.invoice_id.to_string();
    Ok(SendRequest {
        target: operation.declaration().call.target(&[("id", &id)], &[])?,
        body,
    })
}

/// Whether the invoice of an unknown send call has been sent, as far as its status says.
pub fn reconcile_send(invoice: &Invoice, facts: &Facts) -> Found {
    let status = Some(&invoice.status);
    if status == facts.sent.as_ref() {
        Found::Invoice(invoice.id)
    } else if status == facts.not_sent.as_ref() {
        Found::Nothing
    } else {
        Found::Unclear(vec![invoice.id])
    }
}

fn is_one_address(text: &str) -> bool {
    text.split_once('@')
        .is_some_and(|(user, host)| !user.is_empty() && !host.is_empty() && !host.contains('@'))
        && !text
            .chars()
            .any(|c| c.is_whitespace() || matches!(c, ',' | ';' | '<' | '>'))
}
