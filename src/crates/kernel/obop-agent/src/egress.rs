//! What a call to the model passes before it leaves (D54; D110, audit PRV1; D117).
//!
//! The agent's calls are a data flow of the instance like any other: the chat, and what the tools
//! read (masked, but personal data stays in what the person typed), leave for the model's endpoint.
//! The rules and the records are `obop_connectors::assistant`'s: the operator's master switch, the
//! list of hosts, the administrator's policy for the service, the agreement, an instance that is EU
//! only, the data flow log and the records of processing. [`Flow`] puts them in front of the model of
//! one turn:
//!
//! - [`Flow::gate`] is asked before each call, the first of a turn and every later one: a policy may
//!   change while a turn runs. It words a refusal for the person, in the language of the request, and
//!   the log gets a row with the reason.
//! - As the turn's model it keeps the turn's one row in the log, brought up to date before each call.
//!   A call whose row cannot be written is not made (D74).
//!
//! What a connection has and the agent has not: a consent record, a policy per data class and caps
//! of its own. The masking of D40, which withholds the sensitive classes, and the agent's own limits
//! stand in their place. `OBOP_AI=off` and the setting `ai.enabled` stay the agent's own switches.

use crate::chat::SENDS_PER_MINUTE;
use crate::llm::{Allowance, Llm, LlmError, LlmReply, LlmRequest};
use crate::turn::{recorded_name, tool_label};
use obop_commands::locale;
use obop_connectors::assistant::{Refusal, Sent, Service, authorise, leaves, refused};
use obop_connectors::util::sha256_hex;
use obop_storage::Backend;
use serde_json::Value as J;
use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};

/// One sentence for the person, in the order of `locale::LANGUAGES`. All but the English are the
/// machine's drafts.
type Words = [&'static str; 7];

/// Said when the policies could not be read: nothing was sent.
const UNREADABLE: Words = [
    "Data flows could not be checked just now, so nothing was sent to the AI service. This is temporary: try again in a minute.",
    "Die Datenflüsse konnten gerade nicht geprüft werden, daher wurde nichts an den KI-Dienst gesendet. Das ist vorübergehend: Versuchen Sie es in einer Minute erneut.",
    "Les flux de données n’ont pas pu être vérifiés à l’instant, donc rien n’a été envoyé au service d’IA. C’est temporaire : réessayez dans une minute.",
    "Nie udało się teraz sprawdzić przepływu danych, więc nic nie wysłano do usługi AI. To przejściowe: spróbuj ponownie za minutę.",
    "Tietovirtauksia ei voitu juuri nyt tarkistaa, joten tekoälypalveluun ei lähetetty mitään. Tämä on tilapäistä: yritä uudelleen minuutin kuluttua.",
    "Dataflödena kunde inte kontrolleras just nu, så inget skickades till AI-tjänsten. Det är tillfälligt: försök igen om en minut.",
    "No se han podido comprobar los flujos de datos en este momento, así que no se ha enviado nada al servicio de IA. Es temporal: inténtelo de nuevo dentro de un minuto.",
];
/// Said when the operator switched every data flow off.
const FLOWS_OFF: Words = [
    "Data flows are switched off for this instance.",
    "Die Datenflüsse sind in dieser Instanz ausgeschaltet.",
    "Les flux de données sont désactivés sur cette instance.",
    "Przepływ danych jest wyłączony w tej instancji.",
    "Tietovirtaukset on poistettu käytöstä tässä instanssissa.",
    "Dataflödena är avstängda i den här instansen.",
    "Los flujos de datos están desactivados en esta instancia.",
];
/// Said when the operator's list of hosts does not name the model's endpoint.
const HOST_NOT_ALLOWED: Words = [
    "The AI service's address is not on this instance's list of allowed hosts.",
    "Die Adresse des KI-Dienstes steht nicht auf der Liste der erlaubten Hosts dieser Instanz.",
    "L’adresse du service d’IA ne figure pas dans la liste des hôtes autorisés de cette instance.",
    "Adresu usługi AI nie ma na liście dozwolonych hostów tej instancji.",
    "Tekoälypalvelun osoite ei ole tämän instanssin sallittujen isäntien luettelossa.",
    "AI-tjänstens adress finns inte på den här instansens lista över tillåtna värdar.",
    "La dirección del servicio de IA no está en la lista de hosts permitidos de esta instancia.",
];
/// Said when an administrator's policy for the service is off.
const SWITCHED_OFF: Words = [
    "An administrator has switched off the AI service for this instance.",
    "Ein Administrator hat den KI-Dienst für diese Instanz ausgeschaltet.",
    "Un administrateur a désactivé le service d’IA pour cette instance.",
    "Administrator wyłączył usługę AI w tej instancji.",
    "Ylläpitäjä on poistanut tekoälypalvelun käytöstä tässä instanssissa.",
    "En administratör har stängt av AI-tjänsten för den här instansen.",
    "Un administrador ha desactivado el servicio de IA en esta instancia.",
];
/// Said when the instance requires an agreement and the saved policy records none.
const NO_AGREEMENT: Words = [
    "Nothing was sent to the AI service: this instance requires an agreement with it, and none is recorded. An administrator records it in Connectors, under Catalog.",
    "An den KI-Dienst wurde nichts gesendet: Diese Instanz verlangt eine Vereinbarung mit ihm, und es ist keine hinterlegt. Ein Administrator hinterlegt sie in Konnektoren unter Katalog.",
    "Rien n’a été envoyé au service d’IA : cette instance exige un accord avec lui, et aucun n’est enregistré. Un administrateur l’enregistre dans Connecteurs, sous Catalogue.",
    "Nic nie wysłano do usługi AI: ta instancja wymaga umowy z tą usługą, a żadnej nie zapisano. Administrator zapisuje ją w aplikacji Konektory, w sekcji Katalog.",
    "Tekoälypalveluun ei lähetetty mitään: tämä instanssi edellyttää sopimusta sen kanssa, eikä sellaista ole kirjattu. Ylläpitäjä kirjaa sen Liittimet-sovelluksen Luettelo-kohdassa.",
    "Inget skickades till AI-tjänsten: den här instansen kräver ett avtal med den, och inget är registrerat. En administratör registrerar det i Kopplingar, under Katalog.",
    "No se ha enviado nada al servicio de IA: esta instancia exige un acuerdo con él y no hay ninguno registrado. Un administrador lo registra en Conectores, en Catálogo.",
];
/// Said when the instance is EU only and nobody says that the service is in the EU.
const NOT_IN_EU: Words = [
    "Nothing was sent to the AI service: this instance sends personal data only to services in the EU, and this one is not marked as such.",
    "An den KI-Dienst wurde nichts gesendet: Diese Instanz sendet personenbezogene Daten nur an Dienste in der EU, und dieser ist nicht als solcher gekennzeichnet.",
    "Rien n’a été envoyé au service d’IA : cette instance n’envoie des données personnelles qu’à des services situés dans l’UE, et celui-ci n’est pas indiqué comme tel.",
    "Nic nie wysłano do usługi AI: ta instancja wysyła dane osobowe tylko do usług w UE, a ta usługa nie jest tak oznaczona.",
    "Tekoälypalveluun ei lähetetty mitään: tämä instanssi lähettää henkilötietoja vain EU:ssa oleviin palveluihin, eikä tätä palvelua ole merkitty sellaiseksi.",
    "Inget skickades till AI-tjänsten: den här instansen skickar personuppgifter bara till tjänster i EU, och den här är inte markerad som en sådan.",
    "No se ha enviado nada al servicio de IA: esta instancia solo envía datos personales a servicios de la UE, y este no está marcado como tal.",
];
/// Said when the row of the data flow log could not be written: the call was not made.
const NOT_LOGGED: Words = [
    "The data flow could not be written to the log just now, so nothing more was sent to the AI service. This is temporary: try again in a minute.",
    "Der Datenfluss konnte gerade nicht protokolliert werden, daher wurde nichts weiter an den KI-Dienst gesendet. Das ist vorübergehend: Versuchen Sie es in einer Minute erneut.",
    "Le flux de données n’a pas pu être inscrit dans le journal à l’instant, donc rien de plus n’a été envoyé au service d’IA. C’est temporaire : réessayez dans une minute.",
    "Nie udało się teraz zapisać przepływu danych w dzienniku, więc nic więcej nie wysłano do usługi AI. To przejściowe: spróbuj ponownie za minutę.",
    "Tietovirtausta ei voitu juuri nyt kirjata lokiin, joten tekoälypalveluun ei lähetetty enempää. Tämä on tilapäistä: yritä uudelleen minuutin kuluttua.",
    "Dataflödet kunde inte skrivas till loggen just nu, så inget mer skickades till AI-tjänsten. Det är tillfälligt: försök igen om en minut.",
    "No se ha podido anotar el flujo de datos en el registro en este momento, así que no se ha enviado nada más al servicio de IA. Es temporal: inténtelo de nuevo dentro de un minuto.",
];

/// The sentence in the language of the request, English where it asked for none.
fn said(words: &Words) -> String {
    let lang = locale::language().unwrap_or(locale::MANIFEST_LANGUAGE);
    let n = locale::LANGUAGES.iter().position(|l| *l == lang);
    words[n.unwrap_or(0)].to_string()
}

/// What the person is told when a call did not go.
fn sentence(why: &Refusal) -> String {
    said(match why {
        Refusal::StoreBusy(_) => &UNREADABLE,
        Refusal::FlowsOff => &FLOWS_OFF,
        Refusal::HostNotAllowed => &HOST_NOT_ALLOWED,
        Refusal::SwitchedOff => &SWITCHED_OFF,
        Refusal::NoAgreement => &NO_AGREEMENT,
        Refusal::NotInEu => &NOT_IN_EU,
    })
}

/// Whether the instance's data-flow policies let anything go to `service`: what is asked before
/// an administrator's endpoint is asked for its models. `Err` is the sentence for the person.
pub(crate) fn check(b: &dyn Backend, service: &Service) -> Result<(), String> {
    authorise(b, service).map_err(|why| sentence(&why))
}

/// The model of one turn of a person, behind the gate and the data flow log.
pub struct Flow<'a> {
    b: &'a dyn Backend,
    llm: &'a dyn Llm,
    service: Service,
    who: &'a str,
    /// The turn sends earlier messages of the chat too.
    pub history: bool,
    /// The turn's row in the log, once a call of it left.
    row: Mutex<Option<String>>,
}

impl<'a> Flow<'a> {
    pub fn new(b: &'a dyn Backend, llm: &'a dyn Llm, service: Service, who: &'a str) -> Self {
        Flow {
            b,
            llm,
            service,
            who,
            history: false,
            row: Mutex::new(None),
        }
    }

    /// Whether a call may be made now. `Err` is the sentence for the person.
    pub fn gate(&self) -> Result<(), String> {
        let Err(why) = authorise(self.b, &self.service) else {
            return Ok(());
        };
        if let Refusal::StoreBusy(e) = &why {
            // The reason stays in the log: a person is not shown the storage's words.
            eprintln!("ai: the data-flow policies could not be read: {e}");
        } else if obop_storage::limit::allow(
            self.b,
            // A person who asks again and again fills no log.
            &format!("ai_refused:{}", self.who),
            SENDS_PER_MINUTE,
            60_000,
        ) && let Err(e) = refused(self.b, self.who, &why)
        {
            eprintln!("ai: a refused data flow could not be logged: {e}");
        }
        Err(sentence(&why))
    }

    /// Bring the turn's row up to date before a call leaves; a call whose row cannot be written is
    /// not made (D74).
    fn log(&self, req: &LlmRequest) -> Result<(), LlmError> {
        let sent = sent_by(&req.messages, self.history);
        let mut row = self.row.lock().unwrap_or_else(PoisonError::into_inner);
        match leaves(self.b, self.who, row.as_deref(), &sent) {
            Ok(id) => {
                *row = Some(id);
                Ok(())
            }
            Err(e) => {
                eprintln!("ai: a data flow could not be logged, so it was not made: {e}");
                Err(LlmError::Unavailable(said(&NOT_LOGGED)))
            }
        }
    }
}

/// What a request sends, for the log: names and a hash, never the content. The messages of a later
/// call of a turn hold all that the earlier ones sent.
fn sent_by(messages: &[J], history: bool) -> Sent {
    let mut what = vec!["message".to_string()];
    if history {
        what.push("history".into());
    }
    let mut names: HashMap<&str, String> = HashMap::new();
    let mut results = 0;
    let blocks = messages.iter().filter_map(|m| m["content"].as_array());
    for block in blocks.flatten() {
        let text = |k: &str| block[k].as_str().unwrap_or("");
        match text("type") {
            "tool_use" => {
                names.insert(
                    text("id"),
                    recorded_name(text("name"), &block["input"], true),
                );
            }
            // A call that was refused or failed gave the model a sentence and no record.
            "tool_result" if block["is_error"] != true => {
                results += 1;
                let name = names.get(text("tool_use_id")).map_or("", String::as_str);
                let name = tool_label(name).replace("__", ".");
                if !what.contains(&name) {
                    what.push(name);
                }
            }
            _ => {}
        }
    }
    let content = serde_json::to_string(messages).unwrap_or_default();
    Sent {
        what,
        results,
        hash: sha256_hex(content.as_bytes()),
    }
}

impl Llm for Flow<'_> {
    fn complete(&self, req: &LlmRequest) -> Result<LlmReply, LlmError> {
        self.log(req)?;
        self.llm.complete(req)
    }

    /// The call can be given up like the model's own (D119). A turn that was stopped makes no
    /// further call, so none is written down.
    fn complete_unless(
        &self,
        req: &LlmRequest,
        stopped: &dyn Fn() -> bool,
    ) -> Result<LlmReply, LlmError> {
        if stopped() {
            return Err(LlmError::Stopped);
        }
        self.log(req)?;
        self.llm.complete_unless(req, stopped)
    }

    fn endpoint_host(&self) -> Option<String> {
        self.llm.endpoint_host()
    }

    fn allowance(&self) -> Option<Allowance> {
        self.llm.allowance()
    }
}
