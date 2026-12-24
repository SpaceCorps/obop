//! Sentences of the server that a person reads in the assistant's panel, in the language of the
//! request (`obop_commands::locale`). English where the request asked for none.

use obop_commands::locale;

/// One sentence in the seven languages of obop, in the order of `locale::LANGUAGES`.
pub struct Words(pub [&'static str; 7]);

impl Words {
    /// The sentence in the language of the request.
    pub fn now(&self) -> &'static str {
        self.of(locale::language().unwrap_or(locale::MANIFEST_LANGUAGE))
    }

    pub fn of(&self, lang: &str) -> &'static str {
        let n = locale::LANGUAGES.iter().position(|l| *l == lang);
        self.0[n.unwrap_or(0)]
    }
}

/// Every place of the instance was taken for as long as a send waits (`crate::places`). The drafts
/// in the six other languages are the machine's.
pub const BUSY_INSTANCE: Words = Words([
    "Many people are using the assistant right now, and it could not take your message in time. Nothing was done. Send it again in a moment.",
    "Gerade nutzen viele Personen den Assistenten, und er konnte Ihre Nachricht nicht rechtzeitig annehmen. Es wurde nichts ausgeführt. Senden Sie sie in einem Moment erneut.",
    "Beaucoup de personnes utilisent l’assistant en ce moment, et il n’a pas pu prendre votre message à temps. Rien n’a été fait. Renvoyez-le dans un instant.",
    "W tej chwili z asystenta korzysta wiele osób i nie zdążył on przyjąć Twojej wiadomości. Nic nie zostało wykonane. Wyślij ją ponownie za chwilę.",
    "Avustajaa käyttää juuri nyt moni, eikä se ehtinyt ottaa viestiäsi vastaan. Mitään ei tehty. Lähetä viesti hetken kuluttua uudelleen.",
    "Många använder assistenten just nu, och den hann inte ta emot ditt meddelande. Inget har gjorts. Skicka det igen om en stund.",
    "Muchas personas están usando el asistente en este momento y no pudo atender tu mensaje a tiempo. No se hizo nada. Envíalo de nuevo dentro de un momento.",
]);
