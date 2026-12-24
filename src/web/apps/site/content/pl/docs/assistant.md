---
title: "Korzystanie z asystenta AI"
description: "Jak korzystać z asystenta AI w back office obop i jak go skonfigurować: pytanie, zatwierdzanie jego propozycji, wybór poziomu, połączenie modelu z własnym kluczem i znaczenie komunikatów."
lead: "Dla wszystkich, którzy pracują z asystentem, i dla osoby, która go konfiguruje."
---

Co asystent potrafi, do czego nie ma dostępu i co opuszcza Twoją instancję, opisuje strona [Asystent AI](/assistant/). Ta strona jest instrukcją.

## Zapytaj go o coś

1. Wybierz _Asystent AI_ na górnym pasku albo naciśnij Ctrl+J (Cmd+J na Macu). Obok strony, na której jesteś, otworzy się panel. Na bardzo wąskim telefonie przycisk jest w menu konta.
2. Napisz pytanie lub polecenie i naciśnij Enter. Shift+Enter zaczyna nowy wiersz.
3. Przeczytaj odpowiedź. Wiersz _Użyto 1 narzędzia_ można rozwinąć: pokazuje, które polecenie zadziałało, co dostało i co zwróciło.

W tym, co czyta z Twoich rekordów, asystent widzi nazwiska, adresy e-mail i inne pola oznaczone jako dane osobowe tylko jako tokeny zastępcze. Nie może więc szukać kontaktu po nazwisku: podaj mu coś innego, na przykład tytuł leada lub numer zamówienia. W odpowiedzi znów widzisz prawdziwe nazwiska. To, co piszesz, oraz zwykły tekst, na przykład tytuły i opisy, widzi bez zmian: zobacz [Co opuszcza Twoją instancję](/assistant/#co-opuszcza-twoja-instancje-i-dokad-trafia).

_Otwórz jako pełną stronę_ pokazuje ten sam czat na osobnej stronie, obok Twoich wcześniejszych czatów.

## Zdecyduj o tym, co proponuje

Na poziomie _Asystent_ każda zmiana staje się prośbą.

1. W czacie pojawia się karta _Czeka na Twoje zatwierdzenie_. Wybierz _Przejrzyj_.
2. Prośba pokazuje, co by się zmieniło. _Zatwierdź i utwórz_ (albo _Zatwierdź i zapisz_, _Zatwierdź i usuń_) wykonuje zmianę. _Odrzuć_ ją odrzuca, z powodem, jeśli chcesz go podać; asystent może ten powód przeczytać.

Te same prośby są na stronie _Zatwierdzenia_, pod przyciskiem ze znakiem wyboru na górnym pasku. Liczba na nim mówi, ile próśb na Ciebie czeka. Zobacz [Pętlę zatwierdzania](/docs/agents/approvals/).

## Twoje czaty

_Historia czatów_ zawiera listę Twoich czatów. Możesz je przeszukiwać, archiwizować, usuwać i zmieniać ich nazwy.

- W obop tylko Ty możesz otworzyć swoje czaty.
- _Usuń_ na stałe usuwa czat i jego wiadomości z bazy danych. Kopia zapasowa zrobiona wcześniej nadal je zawiera.
- obop nie usuwa czatów samodzielnie. Nie ma jeszcze dla nich okresu przechowywania.

## Wybierz, ile może zrobić sam

Potrzebujesz uprawnienia administratora (`platform.admin`). Otwórz aplikację _Dostosowanie_, a w niej sekcję _AI_, przesuń suwak i wybierz _Zapisz_. Przycisk obok pola wiadomości otwiera ten sam suwak; wybór w tym miejscu działa od razu.

Jest jeden poziom dla całej instancji, więc dotyczy wszystkich. Zmiana zrobiona suwakiem trafia do dziennika bezpieczeństwa.

## Połącz model

Asystent potrzebuje adresu i klucza usługi, która obsługuje Messages API firmy Anthropic. Ustaw jedno i drugie na serwerze i uruchom obop ponownie; jak to zrobić w Dockerze, pokazuje [Używaj go z własnym kluczem](/assistant/#uzywaj-go-z-własnym-kluczem):

```bash
OBOP_AI_BASE_URL=https://api.anthropic.com
OBOP_AI_KEY=your-key
```

| Zmienna                | Co robi                                                                                                                                                                                                                                                                                 | Gdy nie jest ustawiona                                           |
| ---------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ---------------------------------------------------------------- |
| `OBOP_AI_BASE_URL`     | Adres dostawcy modelu albo własnego serwera pośredniczącego. Musi zaczynać się od `https`, mieć ważny certyfikat i prowadzić do publicznego adresu IP: adres w sieci prywatnej lub na tym samym komputerze jest odrzucany. obop wysyła swoje pytania do `/v1/messages` pod tym adresem. | Asystent pokazuje _AI nie jest skonfigurowane_.                  |
| `OBOP_AI_KEY`          | Klucz do tego adresu. obop nigdy go nie pokazuje i nie zapisuje w żadnym dzienniku.                                                                                                                                                                                                     | Asystent pokazuje _AI nie jest skonfigurowane_.                  |
| `OBOP_AI_EU`           | `1` oznacza, że usługa modelu i wszystko, co za nią stoi, przechowuje dane w UE. obop nie może tego sprawdzić: to twoje własne oświadczenie. Ma to znaczenie tylko wtedy, gdy w aplikacji _Konektory_ włączone jest _Tylko UE_.                                                         | Przy włączonym _Tylko UE_ asystent niczego nie wysyła.           |
| `OBOP_AI_MODEL`        | Nazwa modelu.                                                                                                                                                                                                                                                                           | Pierwszy z `OBOP_AI_MODELS`, a bez tej listy `claude-sonnet-5-5` |
| `OBOP_AI_MODELS`       | Lista nazw modeli oddzielonych przecinkami, najwyżej 16. Administrator może wtedy wybrać jeden z nich w aplikacji _Dostosowanie_, w sekcji _AI_.                                                                                                                                        | Tylko ten jeden model                                            |
| `OBOP_AI_AUTONOMY`     | Poziom, dopóki administrator żadnego nie wybierze: `0` Tylko odczyt, `1` Czytaj i przygotowuj, `2` Asystent, `3` Pełny.                                                                                                                                                                 | `2`                                                              |
| `OBOP_AI`              | `off` usuwa asystenta z instancji. Żaden ekran nie może go z powrotem włączyć.                                                                                                                                                                                                          | Asystent jest dostępny.                                          |
| `OBOP_AI_TURNS`        | Nad iloma odpowiedziami cała instancja pracuje jednocześnie, od 1 do 64. Pytanie, dla którego nie ma wolnego miejsca, czeka na nie najwyżej 30 sekund.                                                                                                                                  | `32`                                                             |
| `OBOP_AI_PROMPT_CACHE` | `off` pomija znaczniki, dzięki którym dostawca przez kilka minut przechowuje powtarzaną część zapytania i taniej ją odczytuje. Dla adresu, który je odrzuca.                                                                                                                            | Włączone                                                         |

- **Ustaw limit wydatków u dostawcy.** obop ogranicza rozmiar jednej odpowiedzi (zobacz niżej), ale nie pieniądze, które wydajesz.
- **Zezwól na adres.** Jeśli administrator prowadzi w aplikacji _Konektory_ listę dozwolonych hostów, musi być na niej host tego adresu. Jeśli przepływy danych są tam wyłączone, asystent też jest wyłączony.

## Wyłącz go

Administrator wyłącza go dla wszystkich w aplikacji _Dostosowanie_, w sekcji _AI_, przełącznikiem _Włącz asystenta AI_. Przycisk na górnym pasku wtedy znika. Na serwerze to samo robi `OBOP_AI=off`.

## Limity

- Jedna odpowiedź może zająć 120 sekund, 8 pytań do modelu i 80 000 tokenów. Może od razu zmienić 25 rekordów.
- Jedna osoba może wysłać 20 wiadomości na minutę, a 3 czaty mogą odpowiadać jednocześnie.
- Razem z pytaniem asystent dostaje wcześniejsze wiadomości czatu: najwyżej 30 i najwyżej 24 000 znaków. W czacie, który się bardziej rozrośnie, starsza połowa jest pomijana.
- Prośba, o której nikt nie zdecyduje, kończy się po 7 dniach.

## Co znaczą komunikaty

Pierwszy komunikat jest w języku back office. Pozostałe pochodzą z serwera i są po angielsku.

| Komunikat                                                                 | Co znaczy                                                                                                                                                                                      |
| ------------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| AI nie jest skonfigurowane                                                | Brakuje adresu lub klucza albo przed adresem brakuje `https://`. Zobacz [Połącz model](#połacz-model).                                                                                         |
| The AI key was refused. An administrator must check it.                   | Dostawca nie przyjmuje `OBOP_AI_KEY`.                                                                                                                                                          |
| The AI service does not know the model ...                                | `OBOP_AI_MODEL` wskazuje model, którego dostawca nie ma.                                                                                                                                       |
| The AI service is unavailable. Try again later.                           | Dostawca jest przeciążony lub nieosiągalny albo konto u niego osiągnęło limit lub nie ma już środków. Albo obop odrzuca adres, bo zaczyna się on od `http://` lub prowadzi do sieci prywatnej. |
| I stopped before finishing: ...                                           | Odpowiedź osiągnęła jeden z powyższych limitów. Komunikat mówi, co do tej chwili zmieniono. Poproś o mniej naraz.                                                                              |
| Data flows are switched off for this instance.                            | Administrator wyłączył w _Konektorach_ wszystkie przepływy danych.                                                                                                                             |
| The AI service's address is not on this instance's list of allowed hosts. | Dodaj host z `OBOP_AI_BASE_URL` do listy w _Konektorach_.                                                                                                                                      |
