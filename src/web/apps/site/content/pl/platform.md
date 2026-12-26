---
title: "Platforma"
description: "Jak działa platforma obop: instancje z osobną bazą danych dla każdej firmy, moduły i marketplace, grupy uprawnień, klasy danych i maskowanie, zatwierdzanie oraz interfejsy MCP, REST i CLI."
lead: "Jeden program, jeden model danych, cztery sposoby dostępu. Ta strona wyjaśnia, jak te elementy do siebie pasują."
eyebrow: "Jak to działa"
---

## Jedna instancja na firmę

Każda firma działa we własnej **instancji** z własną bazą danych, własnymi użytkownikami i własnym adresem. Program uruchamiasz samodzielnie: jedno `obop serve` to jedna instancja. Ten sam program ma drugi tryb, platformę zarządzającą (`obop platform serve`), na której można się zarejestrować i tworzyć własne instancje; osoba, która tworzy instancję, zostaje jej pierwszym administratorem. SpaceCorps prowadzi taką platformę na potrzeby bezpłatnej wersji próbnej (wybierz „Wypróbuj za darmo” u góry strony); płatny hosting nie jest jeszcze oferowany. Zobacz [Instancje](/docs/concepts/instances/).

Dane są przechowywane w SQLite (do wypróbowania) albo w PostgreSQL (do prawdziwego użytku). Rekordy są na razie zapisywane jako dokumenty JSON; warstwa poleceń sprawdza typy pól, a menedżer schematu jest w planach.

## Moduły to aplikacje

Aplikacja to **moduł**: opis modeli, pól, grup uprawnień i akcji przepływu pracy. Sześć wbudowanych aplikacji ma swoją stronę w tej witrynie (Kontrahenci, Produkty, CRM, Sprzedaż, Fakturowanie i Konektory). Kolejne 24 są dołączone jako pakiety, a 22 z nich też mają swoją stronę. Aplikacje dodajesz z marketplace jednym kliknięciem albo przesyłasz własny plik.

Ponieważ każdy moduł przechodzi przez jeden rejestr, kontrahent jest tym samym kontrahentem w aplikacjach CRM, Sprzedaż i Fakturowanie, a każdy moduł dostaje to samo API, te same ekrany, uprawnienia i zasady prywatności. Zobacz [Aplikacje i moduły](/docs/concepts/apps-and-modules/) oraz [listę aplikacji](/apps/).

## Marketplace

Marketplace to statyczny serwer, który udostępnia plik `index.json` i po jednym pliku `obop.toml` na pakiet. Wbudowany katalog jest częścią programu; instancję możesz też skierować na własny serwer. Każdy pobrany plik jest sprawdzany tak samo jak plik przesłany ręcznie. Zobacz [Marketplace](/marketplace/).

## Uprawnienia

Modele, pola i akcje wskazują grupy uprawnień, takie jak `crm.user` lub `invoicing.manager`. Ludzie należą do grup; tokeny agentów mają podzbiór grup swojego właściciela. Zobacz [Grupy uprawnień](/docs/concepts/permission-groups/).

## Klasy danych i maskowanie

Każde pole deklaruje klasę danych (brak, katalog publiczny, wewnętrzne, poufne dane kadrowe, szczególna kategoria, dane finansowe, sekret) oraz to, czy zawiera dane osobowe. Ludzie widzą wartości zgodnie ze swoimi uprawnieniami, z wyjątkiem pól klasy sekret, które nigdy nie są zwracane. Agenci widzą dane osobowe jako tokeny zastępcze, a pól z klas wrażliwych nie widzą wcale; mogą przekazywać tokeny z powrotem, aby odwołać się do wartości, nie widząc jej. Zobacz [Klasy danych i maskowanie](/docs/concepts/data-classes-and-masking/).

## Przepływy pracy i zatwierdzanie

Zmiany statusu są nazwanymi akcjami. Akcja może wymagać grupy o większych uprawnieniach i może wymagać zatwierdzenia. Agent może tylko zaproponować akcję wymagającą zatwierdzenia: serwer zwraca plan i niczego nie zmienia, dopóki człowiek tego planu nie zatwierdzi. Usunięcie rekordu agent również może tylko zaproponować. Zobacz [Przepływy pracy i zatwierdzanie](/docs/concepts/workflows-and-approvals/).

## Cztery sposoby dostępu, jeden zestaw poleceń

| Interfejs        | Dla kogo                | Jak                                                                                                                   |
| ---------------- | ----------------------- | --------------------------------------------------------------------------------------------------------------------- |
| Aplikacja webowa | Ludzie                  | Generowana z opisów modułów: listy, tablice, formularze.                                                              |
| REST             | Skrypty, usługi, agenci | `POST /api/{model}/{command}` z tokenem Bearer. [Opis REST](/docs/reference/rest-api/)                                |
| MCP              | Agenci AI               | `obop mcp` przez stdio lub `/mcp` przez HTTP, jedno narzędzie na polecenie. [Połączenie przez MCP](/docs/agents/mcp/) |
| CLI              | Powłoki i cron          | `obop call model command key=value`. [Opis CLI](/docs/reference/cli/)                                                 |

Wszystkie korzystają z tego samego dyspozytora poleceń, więc sprawdzanie uprawnień, maskowanie i zatwierdzanie są identyczne.

## Czego jeszcze nie ma

Warto o tym wiedzieć, zanim się zdecydujesz:

- Poza pakietami deklaratywnymi nie ma jeszcze rozszerzeń z własnym kodem (nie ma komponentów WebAssembly ani aplikacji zdalnych), więc pakiet aplikacji nie wykonuje własnego kodu i nie może deklarować wywołań innych systemów; może jednak deklarować obliczane sumy oraz akcje, które zmieniają inne rekordy w tej samej bazie danych.
- Tylko niektóre aplikacje (na przykład Wydatki, Ewidencja czasu pracy, wnioski urlopowe w aplikacji Kadry, Dokumenty i Pulpity) ograniczają, które rekordy widzi dana osoba. CRM, Sprzedaż i Fakturowanie tego nie robią.
- Dziennik bezpieczeństwa rejestruje na przykład zdarzenia dotyczące kont, logowania, ustawień bezpieczeństwa, modułów i podpisów, ale nie jest historią zmian w rekordach biznesowych.
- Planowany eksport danych całej firmy nie jest jeszcze gotowy. Listę można wyeksportować do CSV z aplikacji webowej (do 20 000 rekordów), a `obop backup --plain` zapisuje rekordy i przesłane pliki z bazy danych do niezaszyfrowanego pliku (wartości krótkotrwałe, takie jak sesje, są pominięte; tajne dane pozostają zaszyfrowane, ale jeśli nie ustawiono `OBOP_SECRET_KEY`, w pliku jest też klucz, który obop dla nich wygenerował).
- Platforma zarządzająca nie włącza zaplanowanych kopii zapasowych instancji, które tworzy (kto uruchamia instancję samodzielnie, może je włączyć).

[Plan rozwoju](/roadmap/) pokazuje, co jest gotowe, a czego jeszcze nie ma.
