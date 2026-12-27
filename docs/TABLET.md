# Tryb tabletu jak Android 17 — plan

Stan 27.12.2026: zrobione też split, bąbelki, krótki/długi panel kafelków,
foldery i siatka ekranu głównego, belka gestów z ustawieniami, opcje w recents
w osobnych kształtach. Poniżej plan z 23.12 (historia).

Prośba (23.12.2026): belka gestów na dole 1:1 jak Android; Start jako szuflada
aplikacji; górny pasek zmienia się w pasek stanu; recents w trzech stylach
(Android / iOS / MIUI); pływające bąbelki z Androida 17; nowy split z Androida 17.

Obecny stan przed pracą: `[theme] tablet_mode`, `leafy-shell/src/tablet.rs`
(pigułka gestu, proste karty recents bez podglądu okien, przytrzymanie →
recents, przeciągnięcie → zminimalizuj/launcher).

## 0. Dotyk w kompozytorze — GOTOWE
- `App::touch_down/motion/up/frame/cancel` (`clients.rs`); seat ma `wl_touch`.
- Pierwszy palec nad UI powłoki (pasek, panele, belki tytułowe, strefa gestów)
  działa jak mysz; palec na oknie i każdy kolejny idzie do aplikacji jako
  `wl_touch` (prawdziwy multi-touch). Kursor znika przy dotyku.
- DRM: `TtyState::touch_point` mapuje na panel eDP z uwzględnieniem obrotu.
- Testy e2e: `the_seat_offers_touch…`, `a_finger_on_shell_ui…`,
  `a_second_finger_goes_to_the_app…`. Niesprawdzone na prawdziwym ekranie.

## 1. Pasek stanu zamiast górnego paska — GOTOWE
- Rola paska `status` (`Config::default_status_bar`, dodawany przez
  `ensure_status_bar` przy pierwszym układzie w trybie tabletu). W trybie
  tabletu widać tylko paski `status`, poza nim tylko pozostałe (dock wraca).
- Edytowalny w edytorze pasków jak każdy pasek („Pasek stanu (tablet)”,
  wybierany automatycznie w trybie tabletu): zegar, ikony, elementy dynamiczne
  (muzyka, wizualizer, data…) w dowolnej strefie.
- Wygląd z AOSP: 24dp, padding 16dp, zegar Google Sans Medium 14sp, ikony
  powiadomień 15dp w slotach 20dp (do 5 + kropka), Wi-Fi 15sp, bateria
  20,6×12sp, 6dp przed baterią; głośność tylko gdy wyciszone, plus ikona DND.
  Kolory single-tone (biały / #99000000). Tło = kolor aplikacji pod spodem
  (sprężyna), przezroczyste nad tapetą.
- Klik w zegar/ikony powiadomień → lista powiadomień, w ikony systemowe → CC.
- Do zrobienia: przeciągnięcie w dół (cień powiadomień / szybkie ustawienia).

## 2. Belka gestów — GOTOWE (bez paska zadań)
- Uchwyt 220×4dp w pasie 32dp (Launcher3), dotknięty rośnie o 20×4dp i idzie
  za palcem do 40dp. Pas zarezerwowany dla powłoki, w kolorze aplikacji.
- Gesty (`tablet.rs`, progi z Quickstep): w górę i puść → ekran główny
  (minimalizuje wszystko), w górę i zatrzymaj (< 0,15 dp/ms przez 120 ms) →
  recents, w bok ≥ 48dp → poprzednia / następna aplikacja, tap → nic,
  bez okien długi ruch w górę → szuflada.
- Wstecz: palec od lewej/prawej krawędzi (18dp, tylko dotyk), strzałka w
  stanach AOSP (wejście → przed progiem → aktywna 48dp, zatwierdzenie 0,85 i
  zanik); próg 48dp, rozbrojenie 32dp niżej. Otwarty panel powłoki zamyka się
  jak Escape, inaczej aplikacja dostaje XF86Back (`KEY_BACK`).
- Nowe okna w trybie tabletu otwierają się zmaksymalizowane (okna dialogowe nie);
  włączenie trybu tabletu maksymalizuje otwarte okna, wyłączenie oddaje im
  dawny rozmiar (`Shell::tablet_maxed`). Paski tytułowe znikają z animacją.
- Do zrobienia: krótki ruch w górę → pasek zadań (transient taskbar = dock).

## 3. Start jako szuflada (all apps)
- Przeciągnięcie w górę z ekranu głównego → pełnoekranowa szuflada: wyszukiwarka
  u góry, siatka A–Z, przewijanie palcem z inercją; zamknięcie gestem w dół.
- Długie przytrzymanie ikony → menu (Info, Bąbelek, Podziel ekran).

## 4. Recents w trzech stylach — GOTOWE (`[theme] recents_style = android|ios|miui`)
- `leafy-shell/src/recents.rs`: układ, przewijanie z inercją, zamykanie
  rzutem, „Wyczyść wszystko”, animacja wejścia/wyjścia. Ustawienia → Tablet →
  „Ostatnie aplikacje”.
- Miniatury na żywo: powłoka podaje `Shell::window_thumbs()` (prostokąt okna,
  zaokrąglony klip karty, pas widoczności, podkład), kompozytor
  (`leafy-compositor/src/thumbs.rs`) rysuje drzewo powierzchni okna w skali
  karty nad sceną powłoki; zaokrąglenie przez shader tekstur
  (`assets/shaders/thumb.frag`, `thumb_fill.frag`), bez kopiowania buforów.
- Otwarcie: bieżąca aplikacja kurczy się do swojej karty, prawdziwe okna
  przygasają (`Shell::windows_alpha`); dotknięcie karty — rośnie z powrotem.
- Android: duża karta ostatniej aplikacji po prawej, starsze w dwóch rzędach na
  lewo, ikona nad kartą, „Wyczyść wszystko” za ostatnią kolumną, rzut w górę
  zamyka. Pasek stanu i uchwyt zostają nad przeglądem.
- iOS: talia nachodzących kart (geometrycznie malejące odstępy), ikona i nazwa
  nad kartą, przyciąganie karta po karcie, rzut w górę zamyka.
- MIUI/HyperOS: siatka 2–4 kolumn przewijana w pionie, nagłówek karty z ikoną
  i nazwą, wolna pamięć u góry, okrągły × na dole, przytrzymanie = kłódka
  (karta zostaje po „Wyczyść”), przesunięcie w bok zamyka.
- Testy: 9 w `recents.rs` + e2e `recents_puts_the_apps_on_cards…`. Podgląd:
  `LEAFY_PREVIEW_TABLET=recents|recents-ios|recents-miui`,
  `LEAFY_PREVIEW_RECENTS_T=0.5` (w połowie otwierania).
- Brak: akcje Zrzut / Zaznacz / Podziel pod dużą kartą (czekają na zrzuty
  ekranu i split).

## Klawiatura ekranowa — GOTOWE
- `leafy-shell/src/osk.rs` + własny serwer `zwp_text_input_v3`
  (`leafy-compositor/src/textinput.rs`). Pokazuje się, gdy pole tekstowe
  dostaje fokus po dotyku, piórze albo padzie — nie po myszce; fizyczny
  klawisz ją chowa. Okno kurczy się nad klawiaturą (jak adjustResize).
- Polski QWERTY z cyframi na długie przytrzymanie, akcenty (ą, ć, ę…),
  symbole, klawiatura numeryczna dla pól liczbowych, auto-wielka litera.
  Tekst idzie przez text-input, a dla aplikacji bez niego — jako klawisze.
- Test e2e `a_finger_on_a_text_field_brings_up_the_keyboard…`; podgląd
  `LEAFY_PREVIEW_TABLET=osk|osk-accents|osk-num`.
- Brak: ręczny przycisk klawiatury, klawiatura na ekranie blokady.

## 5. Split jak Android 17
- Dzielnik z uchwytem; progi 50:50, 70:30, 90:10; strzałki na dzielniku
  przełączają progi; przy 90:10 mała aplikacja przyciemniona, dotknięcie
  zamienia strony. Wejście: akcja „Podziel” w recents lub przeciągnięcie ikony
  do krawędzi.

## 6. Bąbelki jak Android 17
- Dowolna aplikacja jako bąbelek (menu ikony → „Bąbelek”). Na tablecie pasek
  bąbelków przy dolnej krawędzi (do 5), dotknięcie rozwija pływające okno nad
  paskiem z uchwytem u góry; przeciągnięcie uchwytu przenosi na drugą stronę,
  przeciągnięcie na cel × u dołu zamyka.

Kolejność: 1 → 2 → 3 → 4 (miniatury) → 5 → 6. Każdy krok z testami i
podglądem (`LEAFY_PREVIEW_TABLET=1`).
