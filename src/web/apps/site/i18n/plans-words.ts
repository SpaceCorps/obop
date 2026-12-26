import type { PLANS } from "../data/plans.ts";
import type { Locale } from "./types.ts";

/**
 * The words of the PROPOSED hosted plans with AI (D110; docs/spec/hosted-ai.md), in the seven
 * languages of the site. The owner has not decided the plans: the heading and the label of the
 * section are `pricing.proposedTitle` and `pricing.proposedBadge`, and the guard
 * `scripts/lib/pricing.test.ts` holds the words of every language to that (audit SGN6). Numbers
 * come from `data/plans.ts`, never from a translation.
 */
export interface PlanWords {
  /** Starts by saying that this is a proposal and not an offer; the rest is conditional. */
  lead: string;
  /** What the prices are, and that nothing is decided, offered or charged. */
  note: string;
  /** As on the cards of the planned servers above, in the same language. */
  period: string;
  eur: (amount: number) => string;
  blurb: Record<string, string>;
  features: (p: (typeof PLANS)[number]) => string[];
}

// The first line of `features` is the most instances an account may hold, not what the price
// includes: every instance is its own subscription, billed at the plan it is on, with its own
// allowance (audit SGN3, DOC6). The second is in dollars, the unit the proxy meters in. A token
// count is true for one model only (Haiku, the price the figure was converted at), so no page
// states one (audit SGN5).
export const PLAN_WORDS: Record<Locale, PlanWords> = {
  en: {
    lead: "This is a proposal, not an offer. If it is decided, you would sign up, pick a plan, pay and get your own instance with every module and an agent that works through the same commands as you do. You would choose how much it does on its own, from read only to full, and every change it proposes would wait in your approvals inbox unless you say otherwise.",
    note: "Proposed prices in euro per month, excluding VAT. Nothing is decided, offered or charged today. The AI allowance is a cap in US dollars a month on an instance's key at SpaceCorps' model proxy, and it starts again on the first of each month. How many tokens it buys depends on the model, and a stronger model uses it faster. Every plan would have every module. The dedicated servers above are planned apart from this and stay as they are. Self-hosters can use their own AI key with no plan at all.",
    period: "/month",
    eur: (n) => `€${n}`,
    blurb: {
      solo: "For one small business and its first agent.",
      team: "More AI, and a stronger model for harder work.",
      business: "The biggest allowance and all three models.",
    },
    features: (p) => [
      p.instances === 1
        ? "1 instance"
        : `Up to ${p.instances} instances. Each one is billed on its own and has its own AI allowance.`,
      `AI allowance: US$${p.aiCapUsd} a month${p.instances > 1 ? " for each instance" : ""}`,
      `Models: ${p.models.join(", ")}`,
      `Up to ${p.rpm} AI requests a minute`,
      "Every module, no held-back feature",
    ],
  },
  de: {
    lead: "Das ist ein Vorschlag, kein Angebot. Wird er beschlossen, würden Sie sich registrieren, einen Tarif wählen, bezahlen und eine eigene Instanz bekommen, mit jedem Modul und einem Agenten, der mit denselben Befehlen arbeitet wie Sie. Sie würden festlegen, wie viel er allein tut, von „Nur lesen“ bis „Voll“, und jede Änderung, die er vorschlägt, würde auf der Seite „Genehmigungen“ warten, sofern Sie nichts anderes einstellen.",
    note: "Vorgeschlagene Preise in Euro pro Monat, zzgl. MwSt. Heute ist nichts beschlossen, es wird nichts angeboten und nichts berechnet. Das KI-Kontingent ist eine Obergrenze in US-Dollar im Monat auf dem Schlüssel einer Instanz beim Modell-Proxy von SpaceCorps, und es beginnt am Ersten jedes Monats neu. Wie viele Tokens es ergibt, hängt vom Modell ab, und ein stärkeres Modell verbraucht es schneller. Jeder Tarif hätte jedes Modul. Die dedizierten Server oben sind unabhängig davon geplant und bleiben, wie sie sind. Wer obop selbst hostet, kann einen eigenen KI-Schlüssel benutzen, ganz ohne Tarif.",
    period: "/Monat",
    eur: (n) => `${n}\u00a0€`,
    blurb: {
      solo: "Für ein kleines Unternehmen und seinen ersten Agenten.",
      team: "Mehr KI und ein stärkeres Modell für schwierigere Arbeit.",
      business: "Das größte Kontingent und alle drei Modelle.",
    },
    features: (p) => [
      p.instances === 1
        ? "1 Instanz"
        : `Bis zu ${p.instances} Instanzen. Jede wird einzeln abgerechnet und hat ein eigenes KI-Kontingent.`,
      `KI-Kontingent: ${p.aiCapUsd} USD im Monat${p.instances > 1 ? " für jede Instanz" : ""}`,
      `Modelle: ${p.models.join(", ")}`,
      `Bis zu ${p.rpm} KI-Anfragen pro Minute`,
      "Jedes Modul, keine zurückgehaltene Funktion",
    ],
  },
  fr: {
    lead: "C'est une proposition, pas une offre. Si elle était adoptée, vous pourriez vous inscrire, choisir une formule, payer et obtenir votre propre instance, avec tous les modules et un agent qui travaille avec les mêmes commandes que vous. Vous choisiriez ce qu'il fait seul, de « Lecture seule » à « Complète », et chaque modification qu'il propose attendrait dans vos approbations, sauf si vous en décidiez autrement.",
    note: "Prix proposés en euros par mois, hors TVA. Aujourd'hui, rien n'est décidé, rien n'est proposé à la vente et rien n'est facturé. Le quota d'IA est un plafond en dollars américains par mois, sur la clé d'une instance auprès du proxy de modèles de SpaceCorps, et il recommence le premier de chaque mois. Le nombre de tokens qu'il permet dépend du modèle, et un modèle plus puissant l'épuise plus vite. Chaque formule aurait tous les modules. Les serveurs dédiés ci-dessus sont prévus séparément et restent tels quels. Si vous hébergez obop vous-même, vous pouvez utiliser votre propre clé d'IA, sans aucune formule.",
    period: "/mois",
    eur: (n) => `${n}\u00a0€`,
    blurb: {
      solo: "Pour une petite entreprise et son premier agent.",
      team: "Plus d'IA, et un modèle plus puissant pour les tâches plus difficiles.",
      business: "Le plus grand quota et les trois modèles.",
    },
    features: (p) => [
      p.instances === 1
        ? "1 instance"
        : `Jusqu'à ${p.instances} instances. Chacune est facturée séparément et a son propre quota d'IA.`,
      `Quota d'IA : ${p.aiCapUsd} USD par mois${p.instances > 1 ? " pour chaque instance" : ""}`,
      `Modèles : ${p.models.join(", ")}`,
      `Jusqu'à ${p.rpm} requêtes d'IA par minute`,
      "Tous les modules, aucune fonction réservée",
    ],
  },
  pl: {
    lead: "To propozycja, a nie oferta. Gdyby została przyjęta, można by się zarejestrować, wybrać plan, zapłacić i dostać własną instancję ze wszystkimi modułami oraz agentem, który pracuje tymi samymi poleceniami co Ty. Od Ciebie zależałoby, ile robi samodzielnie, od „Tylko odczyt” do „Pełny”, a każda proponowana przez niego zmiana czekałaby w Twojej skrzynce zatwierdzeń, chyba że ustawisz to inaczej.",
    note: "Proponowane ceny w euro za miesiąc, bez VAT. Dziś nic nie jest ustalone, oferowane ani naliczane. Limit AI to miesięczna górna granica w dolarach amerykańskich, ustawiona na kluczu instancji na serwerze pośredniczącym modeli prowadzonym przez SpaceCorps, i zaczyna się od nowa pierwszego dnia każdego miesiąca. Na ile tokenów wystarczy, zależy od modelu, a mocniejszy model zużywa go szybciej. Każdy plan miałby wszystkie moduły. Dedykowane serwery opisane wyżej są planowane niezależnie od tego i pozostają bez zmian. Kto hostuje obop samodzielnie, może używać własnego klucza AI bez żadnego planu.",
    period: "/miesiąc",
    eur: (n) => `${n}\u00a0€`,
    blurb: {
      solo: "Dla jednej małej firmy i jej pierwszego agenta.",
      team: "Więcej AI i mocniejszy model do trudniejszej pracy.",
      business: "Największy limit i wszystkie trzy modele.",
    },
    features: (p) => [
      p.instances === 1
        ? "1 instancja"
        : `Do ${p.instances} instancji. Każda jest rozliczana osobno i ma własny limit AI.`,
      `Limit AI: ${p.aiCapUsd} USD miesięcznie${p.instances > 1 ? " dla każdej instancji" : ""}`,
      `Modele: ${p.models.join(", ")}`,
      `Do ${p.rpm} zapytań do AI na minutę`,
      "Wszystkie moduły, żadnych wstrzymanych funkcji",
    ],
  },
  fi: {
    lead: "Tämä on ehdotus, ei tarjous. Jos se päätettäisiin toteuttaa, rekisteröityisit, valitsisit paketin, maksaisit ja saisit oman instanssin, jossa on kaikki moduulit ja agentti, joka työskentelee samoilla komennoilla kuin sinä. Valitsisit itse, kuinka paljon se tekee yksin, tasosta ”Vain luku” tasoon ”Täysi”, ja jokainen sen ehdottama muutos odottaisi Hyväksynnät-sivulla, ellet määrää toisin.",
    note: "Ehdotetut hinnat euroina kuukaudessa, ilman arvonlisäveroa. Tänään mitään ei ole päätetty, mitään ei tarjota eikä mitään laskuteta. Tekoälykiintiö on kuukauden yläraja Yhdysvaltain dollareina, ja se koskee yhden instanssin avainta SpaceCorpsin mallivälityspalvelimella. Se alkaa uudelleen jokaisen kuukauden ensimmäisenä päivänä. Se, montako tokenia kiintiöllä saa, riippuu mallista, ja tehokkaampi malli kuluttaa sitä nopeammin. Jokaisessa paketissa olisi kaikki moduulit. Yllä olevat omat palvelimet on suunniteltu tästä erillään, ja ne pysyvät ennallaan. Jos ajat obopia itse, voit käyttää omaa tekoälyavaintasi ilman mitään pakettia.",
    period: "/kk",
    eur: (n) => `${n}\u00a0€`,
    blurb: {
      solo: "Yhdelle pienelle yritykselle ja sen ensimmäiselle agentille.",
      team: "Enemmän tekoälyä ja tehokkaampi malli vaativampaan työhön.",
      business: "Suurin kiintiö ja kaikki kolme mallia.",
    },
    features: (p) => [
      p.instances === 1
        ? "1 instanssi"
        : `Enintään ${p.instances} instanssia. Jokaisesta laskutetaan erikseen, ja jokaisella on oma tekoälykiintiönsä.`,
      `Tekoälykiintiö: ${p.aiCapUsd} USD kuukaudessa${p.instances > 1 ? " jokaiselle instanssille" : ""}`,
      `Mallit: ${p.models.join(", ")}`,
      `Enintään ${p.rpm} tekoälypyyntöä minuutissa`,
      "Kaikki moduulit, ei pantattuja ominaisuuksia",
    ],
  },
  sv: {
    lead: "Det här är ett förslag, inte ett erbjudande. Om det beslutas skulle du registrera dig, välja ett paket, betala och få en egen instans med alla moduler och en agent som arbetar med samma kommandon som du. Du skulle välja hur mycket den gör på egen hand, från ”Endast läsning” till ”Fullständig”, och varje ändring den föreslår skulle vänta under Godkännanden om du inte bestämmer något annat.",
    note: "Föreslagna priser i euro per månad, exklusive moms. I dag är inget beslutat, inget erbjuds och inget debiteras. AI-kvoten är ett tak i US-dollar i månaden, satt på en instans nyckel hos SpaceCorps modellproxy, och den börjar om den första i varje månad. Hur många tokens den räcker till beror på modellen, och en starkare modell förbrukar den snabbare. Varje paket skulle ha alla moduler. De dedikerade servrarna ovan planeras för sig och förblir som de är. Den som kör obop själv kan använda sin egen AI-nyckel helt utan paket.",
    period: "/månad",
    eur: (n) => `${n}\u00a0€`,
    blurb: {
      solo: "För ett litet företag och dess första agent.",
      team: "Mer AI och en starkare modell för svårare arbete.",
      business: "Den största kvoten och alla tre modellerna.",
    },
    features: (p) => [
      p.instances === 1
        ? "1 instans"
        : `Upp till ${p.instances} instanser. Varje faktureras för sig och har en egen AI-kvot.`,
      `AI-kvot: ${p.aiCapUsd} USD i månaden${p.instances > 1 ? " för varje instans" : ""}`,
      `Modeller: ${p.models.join(", ")}`,
      `Upp till ${p.rpm} AI-anrop per minut`,
      "Alla moduler, inga undanhållna funktioner",
    ],
  },
  es: {
    lead: "Esto es una propuesta, no una oferta. Si se aprobara, te registrarías, elegirías un plan, pagarías y tendrías tu propia instancia con todos los módulos y un agente que trabaja con los mismos comandos que tú. Elegirías cuánto hace por su cuenta, de «Solo lectura» a «Total», y cada cambio que propusiera esperaría en tu bandeja de aprobaciones, salvo que decidieras otra cosa.",
    note: "Precios propuestos en euros al mes, sin IVA. Hoy no hay nada decidido, no se ofrece nada y no se cobra nada. La cuota de IA es un tope en dólares estadounidenses al mes en la clave de una instancia en el proxy de modelos de SpaceCorps, y se renueva el primer día de cada mes. Cuántos tokens da depende del modelo, y un modelo más potente la gasta más rápido. Cada plan tendría todos los módulos. Los servidores dedicados de arriba están previstos aparte y se quedan como están. Quien aloja obop por su cuenta puede usar su propia clave de IA sin ningún plan.",
    period: "/mes",
    eur: (n) => `€${n}`,
    blurb: {
      solo: "Para una pequeña empresa y su primer agente.",
      team: "Más IA y un modelo más potente para el trabajo más difícil.",
      business: "La cuota más grande y los tres modelos.",
    },
    features: (p) => [
      p.instances === 1
        ? "1 instancia"
        : `Hasta ${p.instances} instancias. Cada una se factura por separado y tiene su propia cuota de IA.`,
      `Cuota de IA: ${p.aiCapUsd} USD al mes${p.instances > 1 ? " para cada instancia" : ""}`,
      `Modelos: ${p.models.join(", ")}`,
      `Hasta ${p.rpm} solicitudes de IA por minuto`,
      "Todos los módulos, sin funciones reservadas",
    ],
  },
};
