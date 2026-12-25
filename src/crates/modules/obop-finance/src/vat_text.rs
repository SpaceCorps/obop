//! The words of the VAT return, and of closing periods: refusals and notes in the languages of
//! the back office. The order of every list is en, de, fr, pl, fi, sv, es.

use obop_commands::locale::language;

fn index(lang: Option<&str>) -> usize {
    match lang {
        Some("de") => 1,
        Some("fr") => 2,
        Some("pl") => 3,
        Some("fi") => 4,
        Some("sv") => 5,
        Some("es") => 6,
        _ => 0,
    }
}

pub(crate) fn say(texts: [&str; 7], values: &[(&str, &str)]) -> String {
    let mut out = texts[index(language())].to_string();
    for (key, value) in values {
        out = out.replace(&format!("{{{key}}}"), value);
    }
    out
}

/// The vouchers of a message: at most `n` named, the others counted.
pub(crate) fn listed<'a>(vouchers: impl ExactSizeIterator<Item = &'a String>, n: usize) -> String {
    let more = vouchers.len().saturating_sub(n);
    let mut out = vouchers
        .take(n)
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join(", ");
    if more > 0 {
        out.push(' ');
        out.push_str(&say(
            [
                "and {n} more",
                "und {n} weitere",
                "et {n} autres",
                "i {n} innych",
                "ja {n} muuta",
                "och {n} till",
                "y {n} más",
            ],
            &[("n", &more.to_string())],
        ));
    }
    out
}

/// An amount of minor units as a number with two decimals.
pub(crate) fn amount(minor: i64) -> String {
    let point = if index(language()) == 0 { '.' } else { ',' };
    let sign = if minor < 0 { "-" } else { "" };
    let abs = minor.unsigned_abs();
    format!("{sign}{}{point}{:02}", abs / 100, abs % 100)
}

/// A rate in basis points as a percentage.
pub(crate) fn rate(bp: i64) -> String {
    let point = if index(language()) == 0 { '.' } else { ',' };
    let (whole, rest) = (bp / 100, (bp % 100).abs());
    match rest {
        0 => whole.to_string(),
        r if r % 10 == 0 => format!("{whole}{point}{}", r / 10),
        r => format!("{whole}{point}{r:02}"),
    }
}

/// The state of a report as it is shown.
pub(crate) fn state(value: &str) -> String {
    let texts = match value {
        "filed" => [
            "filed",
            "eingereicht",
            "déposé",
            "złożona",
            "ilmoitettu",
            "inlämnad",
            "presentado",
        ],
        "approved" => [
            "approved",
            "genehmigt",
            "approuvé",
            "zatwierdzona",
            "hyväksytty",
            "godkänd",
            "aprobado",
        ],
        "proposed" => [
            "proposed",
            "vorgeschlagen",
            "proposé",
            "zaproponowana",
            "ehdotettu",
            "föreslagen",
            "propuesto",
        ],
        other => return other.to_string(),
    };
    say(texts, &[])
}

pub(crate) fn foreign(vouchers: &str, currency: &str, home: &str) -> String {
    say(
        [
            "{v}: booked in {c}, and amounts are not converted to {h}. Reverse them within the same period, or book them in {h}.",
            "{v}: in {c} gebucht, und Beträge werden nicht in {h} umgerechnet. Stornieren Sie sie im selben Zeitraum oder buchen Sie sie in {h}.",
            "{v} : comptabilisé en {c}, et les montants ne sont pas convertis en {h}. Extournez-les dans la même période, ou comptabilisez-les en {h}.",
            "{v}: zaksięgowano w {c}, a kwoty nie są przeliczane na {h}. Odwróć je w tym samym okresie albo zaksięguj w {h}.",
            "{v}: kirjattu valuutassa {c}, eikä summia muunneta valuuttaan {h}. Peruuta ne samalla kaudella tai kirjaa ne valuutassa {h}.",
            "{v}: bokfört i {c}, och belopp räknas inte om till {h}. Återför dem inom samma period, eller bokför dem i {h}.",
            "{v}: contabilizado en {c}, y los importes no se convierten a {h}. Anúlelos en el mismo periodo o contabilícelos en {h}.",
        ],
        &[("v", vouchers), ("c", currency), ("h", home)],
    )
}

pub(crate) fn no_code(tax: &str, vouchers: &str) -> String {
    say(
        [
            "the tax {t} has no VAT code, so its amounts would be left out ({v}). Create a VAT code for it: a code without a box says it is not reported.",
            "Für die Steuer {t} gibt es keinen Umsatzsteuercode, ihre Beträge würden also fehlen ({v}). Legen Sie einen Code an: Ein Code ohne Feld bedeutet, dass sie nicht gemeldet wird.",
            "La taxe {t} n’a pas de code TVA, ses montants seraient donc omis ({v}). Créez un code TVA pour elle : un code sans case indique qu’elle n’est pas déclarée.",
            "Podatek {t} nie ma kodu VAT, więc jego kwoty zostałyby pominięte ({v}). Utwórz dla niego kod VAT: kod bez pola oznacza, że nie jest wykazywany.",
            "Verolla {t} ei ole ALV-koodia, joten sen summat jäisivät pois ({v}). Luo sille ALV-koodi: koodi ilman ruutua tarkoittaa, ettei veroa ilmoiteta.",
            "Momsen {t} har ingen momskod, så dess belopp skulle utelämnas ({v}). Skapa en momskod för den: en kod utan ruta betyder att den inte redovisas.",
            "El impuesto {t} no tiene código de IVA, así que sus importes quedarían fuera ({v}). Cree un código de IVA para él: un código sin casilla indica que no se declara.",
        ],
        &[("t", tax), ("v", vouchers)],
    )
}

pub(crate) fn unreported(tax: &str, account: &str, vouchers: &str) -> String {
    say(
        [
            "VAT of the tax {t} is booked on the VAT account {a}, but its VAT code names no box ({v}).",
            "Umsatzsteuer der Steuer {t} ist auf dem Steuerkonto {a} gebucht, ihr Code nennt aber kein Feld ({v}).",
            "De la TVA de la taxe {t} est comptabilisée sur le compte de TVA {a}, mais son code ne désigne aucune case ({v}).",
            "VAT podatku {t} zaksięgowano na koncie VAT {a}, ale jego kod nie wskazuje żadnego pola ({v}).",
            "Veron {t} arvonlisäveroa on kirjattu ALV-tilille {a}, mutta sen koodissa ei ole ruutua ({v}).",
            "Moms för {t} är bokförd på momskontot {a}, men momskoden anger ingen ruta ({v}).",
            "Hay IVA del impuesto {t} contabilizado en la cuenta de IVA {a}, pero su código no indica ninguna casilla ({v}).",
        ],
        &[("t", tax), ("a", account), ("v", vouchers)],
    )
}

pub(crate) fn no_input_box(voucher: &str, account: &str, code: &str) -> String {
    say(
        [
            "voucher {v}: the account {a} is a VAT account, and no VAT code says which box takes its amount of the reverse charge {c}. Give that input VAT a tax and a VAT code of its own, with a box and this account.",
            "Beleg {v}: Das Konto {a} ist ein Steuerkonto, und kein Umsatzsteuercode sagt, in welches Feld sein Betrag der Steuerschuldumkehr {c} gehört. Geben Sie dieser Vorsteuer eine eigene Steuer und einen eigenen Code mit Feld und diesem Konto.",
            "Pièce {v} : le compte {a} est un compte de TVA et aucun code TVA n’indique dans quelle case va son montant de l’autoliquidation {c}. Donnez à cette TVA déductible sa propre taxe et son propre code, avec une case et ce compte.",
            "Dowód {v}: konto {a} jest kontem VAT, a żaden kod VAT nie wskazuje pola dla jego kwoty z odwrotnego obciążenia {c}. Nadaj temu podatkowi naliczonemu własny podatek i kod VAT z polem i tym kontem.",
            "Tosite {v}: tili {a} on ALV-tili, eikä mikään ALV-koodi kerro, mihin ruutuun sen käännetyn verovelvollisuuden {c} summa kuuluu. Anna tälle vähennettävälle verolle oma vero ja ALV-koodi, jossa on ruutu ja tämä tili.",
            "Verifikation {v}: kontot {a} är ett momskonto, och ingen momskod anger vilken ruta dess belopp av den omvända skattskyldigheten {c} ska till. Ge den ingående momsen en egen moms och momskod med ruta och detta konto.",
            "Comprobante {v}: la cuenta {a} es una cuenta de IVA y ningún código de IVA indica en qué casilla va su importe de la inversión del sujeto pasivo {c}. Dé a ese IVA soportado su propio impuesto y código, con una casilla y esta cuenta.",
        ],
        &[("v", voucher), ("a", account), ("c", code)],
    )
}

pub(crate) fn no_vat_box(voucher: &str, account: &str, code: &str) -> String {
    say(
        [
            "voucher {v}: VAT of the code {c} is booked on the VAT account {a}, and the code names no VAT box.",
            "Beleg {v}: Umsatzsteuer des Codes {c} ist auf dem Steuerkonto {a} gebucht, und der Code nennt kein Steuerfeld.",
            "Pièce {v} : de la TVA du code {c} est comptabilisée sur le compte de TVA {a}, et le code ne désigne aucune case de TVA.",
            "Dowód {v}: VAT kodu {c} zaksięgowano na koncie VAT {a}, a kod nie wskazuje pola VAT.",
            "Tosite {v}: koodin {c} arvonlisäveroa on kirjattu ALV-tilille {a}, eikä koodissa ole veron ruutua.",
            "Verifikation {v}: moms för koden {c} är bokförd på momskontot {a}, och koden anger ingen momsruta.",
            "Comprobante {v}: hay IVA del código {c} contabilizado en la cuenta de IVA {a}, y el código no indica ninguna casilla de IVA.",
        ],
        &[("v", voucher), ("a", account), ("c", code)],
    )
}

pub(crate) fn input_as_base(voucher: &str, amount: &str, account: &str, code: &str) -> String {
    say(
        [
            "voucher {v}: the {m} on account {a} looks like the input VAT of the reverse charge {c}, but would count as its base. Give that line a tax of its own with a VAT code, or take the tax off it.",
            "Beleg {v}: Die {m} auf Konto {a} sehen wie die Vorsteuer der Steuerschuldumkehr {c} aus, würden aber als deren Bemessungsgrundlage zählen. Geben Sie der Zeile eine eigene Steuer mit Umsatzsteuercode, oder nehmen Sie die Steuer von ihr.",
            "Pièce {v} : les {m} du compte {a} ressemblent à la TVA déductible de l’autoliquidation {c}, mais compteraient dans sa base. Donnez à la ligne sa propre taxe avec un code TVA, ou retirez-lui la taxe.",
            "Dowód {v}: kwota {m} na koncie {a} wygląda na podatek naliczony odwrotnego obciążenia {c}, ale liczyłaby się jako jego podstawa. Nadaj tej pozycji własny podatek z kodem VAT albo usuń z niej podatek.",
            "Tosite {v}: tilin {a} summa {m} näyttää käännetyn verovelvollisuuden {c} vähennettävältä verolta, mutta se laskettaisiin veron perusteeseen. Anna riville oma vero ja ALV-koodi tai poista vero riviltä.",
            "Verifikation {v}: {m} på konto {a} ser ut som den ingående momsen för den omvända skattskyldigheten {c}, men skulle räknas in i underlaget. Ge raden en egen moms med momskod, eller ta bort momsen från den.",
            "Comprobante {v}: los {m} de la cuenta {a} parecen el IVA soportado de la inversión del sujeto pasivo {c}, pero contarían como su base. Dé a la línea su propio impuesto con código de IVA, o quítele el impuesto.",
        ],
        &[("v", voucher), ("m", amount), ("a", account), ("c", code)],
    )
}

pub(crate) fn month_shape() -> String {
    say(
        [
            "a month report covers one calendar month, from its first day to its last.",
            "Ein Monatsbericht umfasst genau einen Kalendermonat, vom ersten bis zum letzten Tag.",
            "Un rapport mensuel couvre un seul mois civil, du premier au dernier jour.",
            "Deklaracja miesięczna obejmuje jeden miesiąc kalendarzowy, od pierwszego do ostatniego dnia.",
            "Kuukausiraportti kattaa yhden kalenterikuukauden ensimmäisestä päivästä viimeiseen.",
            "En månadsrapport omfattar en kalendermånad, från första till sista dagen.",
            "Un informe mensual abarca un mes natural, del primer al último día.",
        ],
        &[],
    )
}

pub(crate) fn quarter_shape() -> String {
    say(
        [
            "a quarter report covers one calendar quarter: January to March, April to June, July to September or October to December.",
            "Ein Quartalsbericht umfasst genau ein Kalenderquartal: Januar bis März, April bis Juni, Juli bis September oder Oktober bis Dezember.",
            "Un rapport trimestriel couvre un trimestre civil : de janvier à mars, d’avril à juin, de juillet à septembre ou d’octobre à décembre.",
            "Deklaracja kwartalna obejmuje jeden kwartał kalendarzowy: od stycznia do marca, od kwietnia do czerwca, od lipca do września albo od października do grudnia.",
            "Neljännesvuosiraportti kattaa yhden kalenterivuosineljänneksen: tammi–maaliskuu, huhti–kesäkuu, heinä–syyskuu tai loka–joulukuu.",
            "En kvartalsrapport omfattar ett kalenderkvartal: januari till mars, april till juni, juli till september eller oktober till december.",
            "Un informe trimestral abarca un trimestre natural: de enero a marzo, de abril a junio, de julio a septiembre o de octubre a diciembre.",
        ],
        &[],
    )
}

pub(crate) fn year_shape() -> String {
    say(
        [
            "a year report covers whole months, from the first day of a month to the last day of one, at most 18 months.",
            "Ein Jahresbericht umfasst ganze Monate, vom ersten Tag eines Monats bis zum letzten Tag eines Monats, höchstens 18 Monate.",
            "Un rapport annuel couvre des mois entiers, du premier jour d’un mois au dernier jour d’un mois, au plus 18 mois.",
            "Deklaracja roczna obejmuje pełne miesiące, od pierwszego dnia miesiąca do ostatniego dnia miesiąca, najwyżej 18 miesięcy.",
            "Vuosiraportti kattaa kokonaisia kuukausia, kuukauden ensimmäisestä päivästä kuukauden viimeiseen, enintään 18 kuukautta.",
            "En årsrapport omfattar hela månader, från en månads första dag till en månads sista, högst 18 månader.",
            "Un informe anual abarca meses completos, del primer día de un mes al último de otro, como máximo 18 meses.",
        ],
        &[],
    )
}

pub(crate) fn overlap(name: &str, state_value: &str) -> String {
    say(
        [
            "the report {r} ({s}) already covers some of these days. A return covers either the same days as it, which corrects it, or none of them.",
            "Der Bericht {r} ({s}) umfasst bereits einige dieser Tage. Eine Meldung umfasst entweder dieselben Tage wie er (als Berichtigung) oder keinen davon.",
            "Le rapport {r} ({s}) couvre déjà certains de ces jours. Une déclaration couvre soit les mêmes jours que lui (une correction), soit aucun d’entre eux.",
            "Deklaracja {r} ({s}) obejmuje już część tych dni. Deklaracja obejmuje albo te same dni co ona (jako korekta), albo żadnego z nich.",
            "Raportti {r} ({s}) kattaa jo osan näistä päivistä. Raportti kattaa joko samat päivät kuin se (korjaus) tai ei yhtään niistä.",
            "Rapporten {r} ({s}) omfattar redan några av dessa dagar. En rapport omfattar antingen samma dagar som den (en rättelse) eller ingen av dem.",
            "El informe {r} ({s}) ya abarca algunos de estos días. Un informe abarca los mismos días que él (una corrección) o ninguno de ellos.",
        ],
        &[("r", name), ("s", &state(state_value))],
    )
}

pub(crate) fn stale(boxes: &str) -> String {
    say(
        [
            "the figures of this report are no longer what the ledger gives for its days (box {b}). Compute it again (withdraw it first if it is proposed).",
            "Die Zahlen dieses Berichts stimmen nicht mehr mit dem Hauptbuch für seine Tage überein (Feld {b}). Berechnen Sie ihn neu (ziehen Sie ihn vorher zurück, falls er vorgeschlagen ist).",
            "Les chiffres de ce rapport ne correspondent plus au grand livre pour ses jours (case {b}). Recalculez-le (retirez-le d’abord s’il est proposé).",
            "Liczby w tej deklaracji nie zgadzają się już z księgą za jej okres (pole {b}). Przelicz ją (jeśli jest zaproponowana, najpierw ją wycofaj).",
            "Raportin luvut eivät enää vastaa pääkirjaa sen päivien osalta (ruutu {b}). Laske se uudelleen (peruuta ehdotus ensin, jos se on ehdotettu).",
            "Rapportens siffror stämmer inte längre med huvudboken för dess dagar (ruta {b}). Beräkna den på nytt (dra tillbaka den först om den är föreslagen).",
            "Las cifras de este informe ya no coinciden con el mayor para sus días (casilla {b}). Vuelva a calcularlo (retírelo antes si está propuesto).",
        ],
        &[("b", boxes)],
    )
}

pub(crate) fn into_return(date: &str, name: &str, state_value: &str) -> String {
    say(
        [
            "the entry has VAT and is dated {d}, inside the days of the VAT return {r}, which is {s}. Date it later, or first create a new report for the same days as a correction.",
            "Die Buchung enthält Umsatzsteuer und ist auf den {d} datiert, im Zeitraum der Umsatzsteuermeldung {r} ({s}). Datieren Sie sie später, oder legen Sie zuerst für dieselben Tage einen neuen Bericht als Berichtigung an.",
            "L’écriture contient de la TVA et porte la date du {d}, comprise dans la déclaration de TVA {r} ({s}). Datez-la plus tard, ou créez d’abord un nouveau rapport pour les mêmes jours à titre de correction.",
            "Zapis zawiera VAT i ma datę {d}, w okresie deklaracji VAT {r} ({s}). Nadaj mu późniejszą datę albo najpierw utwórz nową deklarację za te same dni jako korektę.",
            "Kirjauksessa on arvonlisäveroa ja sen päivä {d} kuuluu ALV-ilmoituksen {r} ({s}) ajalle. Päivää se myöhemmäksi, tai luo ensin samoille päiville uusi raportti korjaukseksi.",
            "Verifikationen har moms och är daterad {d}, inom dagarna för momsrapporten {r} ({s}). Datera den senare, eller skapa först en ny rapport för samma dagar som rättelse.",
            "El asiento tiene IVA y está fechado el {d}, dentro de los días de la declaración de IVA {r} ({s}). Póngale una fecha posterior, o cree primero un informe nuevo para los mismos días como corrección.",
        ],
        &[("d", date), ("r", name), ("s", &state(state_value))],
    )
}

pub(crate) fn unverified() -> String {
    say(
        [
            "UNVERIFIED: the codes, boxes and rates are your own and were not checked against Skatteverket (SKV 4700). The report stays a draft.",
            "UNGEPRÜFT: Codes, Felder und Sätze sind Ihre eigenen und wurden nicht mit dem Skatteverket (SKV 4700) abgeglichen. Der Bericht bleibt ein Entwurf.",
            "NON VÉRIFIÉ : les codes, cases et taux sont les vôtres et n’ont pas été comparés avec Skatteverket (SKV 4700). Le rapport reste un brouillon.",
            "NIEZWERYFIKOWANE: kody, pola i stawki są Twoje i nie zostały sprawdzone ze Skatteverket (SKV 4700). Deklaracja pozostaje wersją roboczą.",
            "VARMENTAMATON: koodit, kentät ja verokannat ovat omiasi, eikä niitä ole tarkistettu Skatteverketin (SKV 4700) mukaan. Raportti pysyy luonnoksena.",
            "OVERIFIERAT: koderna, rutorna och skattesatserna är dina egna och har inte kontrollerats mot Skatteverket (SKV 4700). Rapporten förblir ett utkast.",
            "SIN VERIFICAR: los códigos, casillas y tipos son suyos y no se han contrastado con Skatteverket (SKV 4700). El informe sigue siendo un borrador.",
        ],
        &[],
    )
}

pub(crate) fn box_unverified() -> String {
    say(
        [
            "At least one box of the chart is not verified by an approver.",
            "Mindestens ein Feld ist noch nicht von einem Genehmiger geprüft.",
            "Au moins une case n’a pas été vérifiée par un approbateur.",
            "Co najmniej jedno pole nie zostało zweryfikowane przez osobę zatwierdzającą.",
            "Vähintään yhtä ruutua hyväksyjä ei ole tarkistanut.",
            "Minst en ruta är inte verifierad av en attestant.",
            "Al menos una casilla no ha sido verificada por un aprobador.",
        ],
        &[],
    )
}

pub(crate) fn whole_kronor() -> String {
    say(
        [
            "Each box of the return is in whole kronor, the öre dropped. The report keeps the exact amounts of the ledger.",
            "Jedes Feld der Meldung ist in ganzen Kronen, die Öre werden weggelassen. Der Bericht behält die genauen Beträge aus dem Hauptbuch.",
            "Chaque case de la déclaration est en couronnes entières, les öre étant supprimés. Le rapport conserve les montants exacts du grand livre.",
            "Każde pole deklaracji jest w pełnych koronach, z pominięciem öre. Raport zachowuje dokładne kwoty z księgi.",
            "Ilmoituksen jokainen ruutu on täysinä kruunuina, äyrit jätetään pois. Raportti säilyttää pääkirjan tarkat summat.",
            "Varje ruta i deklarationen anges i hela kronor, med öretalen borttagna. Rapporten behåller huvudbokens exakta belopp.",
            "Cada casilla de la declaración va en coronas enteras, sin los öre. El informe conserva los importes exactos del mayor.",
        ],
        &[],
    )
}

pub(crate) fn correction(name: &str, state_value: &str) -> String {
    say(
        [
            "The report {r} for the same days is {s}: this one corrects it.",
            "Der Bericht {r} für dieselben Tage ist {s}: Dieser berichtigt ihn.",
            "Le rapport {r} pour les mêmes jours est {s} : celui-ci le corrige.",
            "Deklaracja {r} za te same dni ma status „{s}”: ta ją koryguje.",
            "Raportti {r} samoilta päiviltä on {s}: tämä korjaa sen.",
            "Rapporten {r} för samma dagar är {s}: denna rättar den.",
            "El informe {r} para los mismos días está {s}: este lo corrige.",
        ],
        &[("r", name), ("s", &state(state_value))],
    )
}

pub(crate) fn moved(code: &str, account: &str, own: &str, boxed: &str, vouchers: &str) -> String {
    say(
        [
            "VAT of the code {c} is booked on account {a}, not on its VAT account {o}, and is counted in box {b} ({v}).",
            "Umsatzsteuer des Codes {c} ist auf Konto {a} statt auf seinem Steuerkonto {o} gebucht und wird in Feld {b} gezählt ({v}).",
            "De la TVA du code {c} est comptabilisée sur le compte {a} et non sur son compte de TVA {o}, elle est comptée dans la case {b} ({v}).",
            "VAT kodu {c} zaksięgowano na koncie {a}, a nie na jego koncie VAT {o}, i liczy się w polu {b} ({v}).",
            "Koodin {c} arvonlisäveroa on kirjattu tilille {a} eikä sen ALV-tilille {o}, ja se lasketaan ruutuun {b} ({v}).",
            "Moms för koden {c} är bokförd på konto {a}, inte på dess momskonto {o}, och räknas i ruta {b} ({v}).",
            "Hay IVA del código {c} contabilizado en la cuenta {a} y no en su cuenta de IVA {o}, y se cuenta en la casilla {b} ({v}).",
        ],
        &[
            ("c", code),
            ("a", account),
            ("o", own),
            ("b", boxed),
            ("v", vouchers),
        ],
    )
}

pub(crate) fn mismatch(code: &str, percent: &str, vouchers: &str) -> String {
    say(
        [
            "The VAT of the code {c} is not {p} % of its base in: {v}. Check these entries.",
            "Die Umsatzsteuer des Codes {c} ist in diesen Belegen nicht {p} % der Bemessungsgrundlage: {v}. Prüfen Sie diese Buchungen.",
            "La TVA du code {c} n’est pas {p} % de sa base dans : {v}. Vérifiez ces écritures.",
            "VAT kodu {c} nie stanowi {p} % jego podstawy w: {v}. Sprawdź te zapisy.",
            "Koodin {c} arvonlisävero ei ole {p} % sen perusteesta näissä: {v}. Tarkista nämä kirjaukset.",
            "Momsen för koden {c} är inte {p} % av underlaget i: {v}. Kontrollera dessa verifikationer.",
            "El IVA del código {c} no es el {p} % de su base en: {v}. Revise estos asientos.",
        ],
        &[("c", code), ("p", percent), ("v", vouchers)],
    )
}
