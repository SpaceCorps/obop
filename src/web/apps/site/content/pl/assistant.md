---
title: "Asystent AI"
description: "Asystent AI w back office obop: co potrafi, cztery poziomy tego, ile może zrobić sam, do czego nie ma dostępu, co opuszcza Twoją instancję i jak używać go z własnym kluczem."
lead: "Pytaj o własne rekordy zwykłymi słowami albo powiedz, co ma się zmienić. Ty decydujesz, ile może zrobić sam, a zatwierdzać może tylko człowiek."
eyebrow: "W back office"
---

Back office obop ma asystenta AI. Jest częścią bezpłatnego wydania na licencji AGPL-3.0-only, tak jak wszystko inne w obop. Odpowiada, gdy osoba prowadząca instancję połączy z nim model AI: zobacz [Używaj go z własnym kluczem](#uzywaj-go-z-własnym-kluczem).

## Stan na dziś

- Asystent jest nowy. Testowaliśmy go ze skryptem, który zastępuje model AI, a jeszcze nie z prawdziwym modelem.
- W bezpłatnej wersji próbnej nie jest podłączony żaden model AI, więc asystent tam nie odpowiada.
- Plany hostingu z limitem AI to propozycja. Nie są postanowione, nie są oferowane i nie pobieramy za nie opłat; zobacz [Cennik](/pricing/).

## Co potrafi

Otwórz go przyciskiem _Asystent AI_ na górnym pasku albo skrótem Ctrl+J (Cmd+J na Macu) i napisz, czego chcesz się dowiedzieć lub co ma się stać.

<figure class="shot">
<img src="/pictures/assistant/chat.pl.png" alt="Asystent w back office. Osoba pyta, które leady są jeszcze otwarte, i dostaje listę czterech z ich sumą. Potem prosi o nowy lead dla kawiarni, a karta informuje, że ta zmiana czeka na zatwierdzenie." width="640" height="880" loading="lazy">
<figcaption>Prawdziwy back office z przykładowymi danymi. Odpowiedzi na tym obrazie pochodzą ze skryptu, a nie z modelu AI.</figcaption>
</figure>

- **Odpowiada na podstawie Twoich rekordów.** Zapytaj, które leady są jeszcze otwarte i ile są razem warte. Nazwiska i adresy e-mail widzi tylko jako tokeny zastępcze, więc nie może szukać kontaktu po nazwisku: pytaj o tytuł leada lub numer zamówienia. Wiersz nad odpowiedzią można rozwinąć: pokazuje, których narzędzi użył.
- **Tworzy i zmienia rekordy.** Kontakt, zadanie, ofertę. Ty decydujesz, ile z tego dzieje się bez pytania, zobacz niżej.
- **Używa tych samych poleceń co Ty.** Każda aplikacja przynosi swoje polecenia, więc asystent może pracować także z nową aplikacją.
- **Ma Twoje uprawnienia i nigdy większych.** Aplikacja lub rekord niedostępne dla Ciebie są niedostępne także dla asystenta, gdy pracuje dla Ciebie.

## Ile może zrobić sam

Administrator wybiera jeden z czterech poziomów dla całej instancji w aplikacji _Dostosowanie_, w sekcji _AI_. Nowa instancja zaczyna od poziomu _Asystent_.

<div class="levels">

| Poziom                   | Dzieje się od razu                    | Czeka na człowieka                                                                                                                            |
| ------------------------ | ------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------- |
| Tylko odczyt             | Czytanie i odpowiadanie               | Nic. Niczego nie może zmienić.                                                                                                                |
| Odczyt i przygotowywanie | Czytanie, tworzenie i edycja rekordów | Nic. Nie może potwierdzać, wysyłać, płacić ani usuwać i nie może zmienić statusu.                                                             |
| Asystent                 | Czytanie i odpowiadanie               | Każda zmiana                                                                                                                                  |
| Pełny                    | Czytanie, tworzenie i edycja rekordów | Każdy inny krok, [do którego ma dostęp](#do-czego-nie-ma-dostepu), na przykład potwierdzenie zamówienia, zmiana statusu lub usunięcie rekordu |

</div>

<figure class="shot">
<img src="/pictures/assistant/levels.pl.png" alt="Sekcja AI w aplikacji Dostosowanie: przełącznik, który włącza asystenta, i suwak z czterema pozycjami: Tylko odczyt, Czytaj i przygotowuj, Asystent i Pełny. Stoi na pozycji Asystent." width="672" height="256" loading="lazy">
<figcaption>Cztery poziomy w aplikacji Dostosowanie.</figcaption>
</figure>

## Nigdy nie zatwierdza własnych zmian

Zmiana, która czeka, jest w Twojej skrzynce zatwierdzeń. Prośba pokazuje, co by się zmieniło oraz kto i kiedy o to poprosił. Zatwierdzić lub odrzucić może ją tylko człowiek, i to taki, który ma uprawnienie do tej zmiany. Asystent nie ma żadnej możliwości, żeby coś zatwierdzić, i nie może zmienić własnego poziomu.

<figure class="shot">
<img src="/pictures/assistant/approval.pl.png" alt="Prośba w skrzynce zatwierdzeń: agent prosi o utworzenie leada z oczekiwanym przychodem 4800.00, etapem Nowe i tytułem Café Nordlicht: nowe stoły. Poniżej są przyciski Odrzuć oraz Zatwierdź i utwórz." width="448" height="420" loading="lazy">
<figcaption>Zmiana z pierwszego obrazu. Nic nie powstaje, dopóki człowiek nie naciśnie przycisku.</figcaption>
</figure>

Prośba, o której nikt nie zdecyduje, kończy się po 7 dniach i nic się nie dzieje.

## Do czego nie ma dostępu

Na każdym poziomie i bez względu na to, kto prosi, nie ma wśród jego narzędzi:

- użytkowników i ich uprawnień, haseł, kluczy, tokenów, zalogowanych urządzeń i sposobów logowania
- dziennika bezpieczeństwa, połączeń z innymi systemami oraz instalowania i aktualizowania aplikacji
- aplikacji Kadry, a także płac i oceny zdolności kredytowej, gdyby jakaś aplikacja kiedyś je wprowadziła
- żadnego kroku, który wymaga uprawnień kierownika, osoby zatwierdzającej lub administratora, na przykład księgowania faktury

To robisz samodzielnie, w tym samym back office. Aplikacji Ewidencja czasu pracy, Planowanie i Wydatki nie ma na tej liście: tam asystent pracuje z Twoimi uprawnieniami, tak jak wszędzie indziej.

## Co opuszcza Twoją instancję i dokąd trafia

Wewnątrz obop nie działa żaden model AI. Żeby Ci odpowiedzieć, Twoja instancja wysyła tekst do modelu, który z nią połączono.

- **To, co piszesz, jest wysyłane słowo w słowo**, razem z maksymalnie 30 wcześniejszymi wiadomościami z tego samego czatu i opisem narzędzi asystenta.
- **To, co zwraca narzędzie, też jest wysyłane, ale dane osobowe są zastąpione.** Pole oznaczone jako dane osobowe trafia tam jako token zastępczy, na przykład `CONTACT_NAME_1`. Pola oznaczone jako wrażliwe, na przykład kadrowe i zdrowotne, są pomijane. Twoja instancja wstawia prawdziwe nazwy z powrotem, zanim pokaże Ci odpowiedź.
- **Zwykły tekst jest wysyłany bez zmian.** Tytuł lub opis nie jest oznaczony jako dane osobowe, więc nazwisko, które ktoś tam wpisał, nie jest zastępowane. To samo dotyczy Twoich wiadomości: nie wpisuj tego, czego model nie powinien zobaczyć.
- **Na własnym serwerze to Ty wybierasz, dokąd trafia tekst.** Idzie pod jeden adres, który podasz, i pod żaden inny. SpaceCorps nie jest na tej drodze.

obop przechowuje Twoje czaty w bazie danych Twojej instancji. Jak długo dostawca przechowuje to, co otrzymał, określają jego warunki. W obop tylko Ty możesz otworzyć swoje czaty, nie może tego nawet administrator; osoba, która prowadzi samą bazę danych, może je przeczytać. Administrator widzi w dzienniku bezpieczeństwa, kiedy i jak często używasz asystenta, ale nie widzi, co piszesz. Czat możesz usunąć w każdej chwili. obop na razie nie usuwa starych czatów samodzielnie.

## Używaj go z własnym kluczem

Na własnym serwerze asystent potrzebuje dwóch dodatkowych ustawień: adresu i klucza dostawcy modelu. W Dockerze usuń stary kontener i uruchom go ponownie tym samym poleceniem co dotąd, z tym samym obrazem i wszystkimi dotychczasowymi ustawieniami. Nowe są tylko dwa wiersze z `OBOP_AI`:

```bash
docker rm -f obop
docker run -d --name obop -p 8080:8080 \
  -e OBOP_DATABASE_URL=postgres://user:password@host:5432/obop \
  -e OBOP_AI_BASE_URL=https://api.anthropic.com \
  -e OBOP_AI_KEY="$YOUR_KEY" \
  obop
```

`docker rm` usuwa kontener, a nie Twoje rekordy: one są w PostgreSQL. W Docker Compose dodaj oba ustawienia w pliku `docker-compose.yml`, w sekcji `environment` usługi `obop`, i uruchom `docker compose up -d`.

Pod tym adresem musi działać Messages API firmy Anthropic; może to być też Twój własny serwer pośredniczący. Adres musi zaczynać się od `https://`, mieć ważny certyfikat i prowadzić do publicznego adresu IP: obop odrzuca adres w sieci prywatnej lub na tym samym komputerze. Dostawca rozlicza się bezpośrednio z Tobą, a obop nic do tego nie dolicza. Wszystkie ustawienia są w dokumentacji, na stronie [Korzystanie z asystenta AI](/docs/assistant/). Jeśli go nie chcesz, `OBOP_AI=off` usuwa go z instancji.

Wolisz użyć agenta, którego już masz? Daj mu własny token: zobacz [Agenci](/docs/agents/).
