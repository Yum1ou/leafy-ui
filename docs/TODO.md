# Do zrobienia (żywa lista)

Aktualizować po każdej rundzie: dopisać nowe, skreślić (usunąć) zrobione.
Szczegóły starszych braków: `docs/AUDIT.md`. Pełna lista opcji Glitter:
`glitter-settings/shell.qml` w repo Glitter.

## Launchery, animacje, muzyka, dymki (28.12.2026)

- Launcher Minecrafta (`leafy-app craft`): sprawdzone pobranie 1.21.1 z Fabric
  i 8 modami oraz start dema przez Waylanda. Niesprawdzone: logowanie Microsoft
  (Mojang musi dopuścić numer aplikacji), bardzo stare wersje, musl (Java z
  systemu), aarch64, dźwięk w grze. Brak: ikony gry w docku, aktualizacji
  modów, paczek modów, Forge/NeoForge, ikon modów na liście.
- Własny klient Minecrafta w Ruście: osobny duży projekt. Początek: wejście na
  serwer jednej wersji, chodzenie, bloki; tekstury z kupionej gry.
- Roblox na wzór Sobera: osobny duży projekt (tygodnie).
- Steam na musl bez X11: tylko przez kontener z glibc; realne dla gier bez
  zabezpieczeń Steam (SteamCMD + umu + Proton-CachyOS na Waylandzie).
- Lekkie YouTube, Discord i LibreWolf: osobne przełączniki, domyślnie wyłączone.
- EQ w DAC-u Snowsky: włącza się dopiero od firmware 1.3.0 i na takim nie był
  próbowany. Zapisu presetów w DAC-u nie ma (celowo).
- Crossfade nie działa przy graniu prosto na DAC.
- Rysowanie i animacje sprawdzone sztucznym piórem i palcami w maszynie; na
  prawdziwym Surface nie. Przeciąganie klatek na pasku nieobejrzane.
- Niesprawdzone: dymki szukania i powiadomień na bocznych paskach, pobieranie
  zestawów emoji w sesji, spinner z rozmachem, automatyczny oszczędzacz i jego
  jasność, kompaktowe paski z aplikacjami X11 i w trybie scrolling, jasny motyw
  nowych widżetów.
- Dodatki mogą dawać widżety i elementy paska; nie mogą kafelków CC ani aplikacji.

## Własny pakiet biurowy i graficzny

- Gotowe: Arkusze, Dokumenty, Prezentacje, Wektory, PDF (opis w `CLAUDE.md`).
- Dokumenty: bez nagłówków i stopek stron, przypisów, komentarzy i śledzenia
  zmian; prawdziwe pliki z Worda niesprawdzone.
- Prezentacje: bez animacji, notatek prelegenta i wykresów (cudze wykresy
  znikają); sprawdzone 6 plików z testów python-pptx i Apache POI.
- Wektory: gradient ma dwa kolory; bez masek, filtrów i operacji na kształtach.
- PDF: czytanie przez poppler; formularzy nie wypełnia (można pisać po
  wierzchu), zablokowanych hasłem nie otwiera.
- Drukowania nie ma nigdzie (jest eksport do PDF).
- Arkusze: wykres nie zapisuje się w pliku; bez scalania komórek, obramowań i
  filtrów (scalone z xlsx otwierają się jako zwykłe). Otwieranie plików z
  prawdziwego Excela niesprawdzone.

## Tiling i scrolling (27.12.2026)

- Sprawdzone w maszynie wirtualnej: skróty, przeciąganie za pasek i z Super,
  krawędzie, kolumny, wysyłanie na pulpit, okno pływające, brak pasków.
- Niesprawdzone na sprzęcie: trzy palce na touchpadzie (tylko test), X11,
  dwa monitory (układane są okna głównego; taśma wystaje na sąsiedni ekran).
- Brak: grupy kart i układ master z Hyprlanda, przegląd (overview) z niri,
  pulpit jadący za palcami 1:1, wybór domyślnej szerokości kolumny.
- Bardzo małe kafelki: aplikacje Leafy poniżej swojego minimum nachodzą na siebie.

## Leafy Login (27.12.2026)

- Sprawdzone: w oknie z atrapą greetd (złe hasło, drugie pytanie PAM, start
  sesji), podgląd, edytor układu, zapis; `login.sh` w fałszywym systemie
  (bwrap, atrapa systemctl): instalacja, włączenie, cofnięcie, usunięcie.
- Niesprawdzone: logowanie na prawdziwym komputerze (w maszynie działa),
  seatd, usypianie z ekranu logowania, kilka kont naraz, openrc/dinit/runit,
  odcisk palca, dwa monitory, przycisk Zainstaluj w Ustawieniach (pkexec).

## Runda 27.12.2026: niesprawdzone

- Discord po zalogowaniu: panel na dole i emotki sprawdzone tylko na udawanej
  stronie z jego stylami. Kolumna z boku: szerokość wymuszona, bo sesja
  pamiętała węższą; zwinięty pasek (`launcherExpanded=false`) dalej psuje układ.
- Ile prądu bierze tapeta ruszająca się pod zmaksymalizowanym oknem.

- Testy (`cargo test`) dopisują brakujące klucze do prawdziwego `leafy.conf`
  (wartości bez zmian): znaleźć, który test, a na razie puszczać z
  `XDG_CONFIG_HOME` ustawionym na folder tymczasowy.
- DRM i greetd sprawdzone w maszynie wirtualnej (rysowanie programowe): pulpit,
  skróty, okna, skala 2, obrót 90°, tryb tabletu, Leafy Login. Nie na układzie
  graficznym Surface: płynność (patrz `session.log`), dotyk, pióro.
- Prawdziwy DRM: niższe rozdzielczości bez pasów (`own_shape`), gra na pełnym
  ekranie bez rysowania pod nią (`solo`), sam klawisz Super+Shift+S.
- `install.sh` z LibreWolfem i `MUST`: nieuruchomiony; build na Void (musl)
  i Alpine przeszedł przed pakietem biurowym.
- Google Chrome/Edge: tylko kolor, bez szkła. Chromium otwarty przez inny
  program (link) jest zwykły do następnego startu z Leafy. Flatpaki
  przeglądarek nieuruchomione.
- Piaskownica: paczki Debiana/Fedory, Ruffle, Darling, Wine.

## Runda 25–27.12.2026: zostało

- Aplikacje dodatkowe: aktualizacja z GitHuba (`Store` porównuje commit) i
  instalacja „gry” niesprawdzone; aktualizacja samego LeafyUI przez pkexec (instalacja systemowa) nieklikana.
  `install.sh` po podziale tylko sprawdzony składniowo, jego dwa buildy osobno.
- Tapety: Wallhaven (`walls.rs` `haven`) nie umie odfiltrować AI, więc biorę
  tylko dodane przed 2022-07. Brak: filtr proporcji ekranu i układu pionowego.
- Automatyzacje: sprawdzone godzina → powiadomienie i „Uruchom teraz”;
  Wi-Fi, Bluetooth, ładowarka, sen, blokada tylko testy. Pomysły: warunek
  „jeśli”, skrót klawiszowy, kafelek w CC.
- Nieobejrzane: menu zasilania, edytor pasków, okno AI i mini czat,
  karty ekranu blokady, ramka akcentu na pasku i docku, budzik o godzinie,
  przyciski w dymku powiadomienia, opcje folderu w edycji, Ctrl+kółko.
- Kafelki lupy, odwróconych kolorów, samolotu, mikrofonu, oszczędzania i
  nagrywarki: nieklikane (zmieniają prawdziwy system). Brak hotspotu.
- Szkice animacji poza sprężynami (`exp`, `ease_out_cubic`) podpiąć pod
  `set_motion`.
- Tłumaczenia (de fr es it cs pt uk ru) bez sprawdzenia przez native'ów.
- Emoji tylko do aplikacji z text-input; brak flag i odcieni skóry; własny
  tekst Leafy nie rysuje kolorowych emoji.
- Prawdziwy DRM: usypianie, klapa, wygaszanie, pióro, dotyk, koszt CPU.
- Powtórzony kod: `unescape` ×4.

## Ekran konsolowy i przeglądarki: niesprawdzone

- Prawdziwy pad, wstrzymywanie gry, uruchamianie gier z ekranu konsolowego.
- Lutris, Heroic/Epic i emulatory: tylko testy, na tym komputerze brak gier.
- Strony obejrzane w LibreWolfie (ciemny motyw, bez logowania): Wikipedia,
  GitHub, YouTube, m.youtube, Reddit, Twitch, DuckDuckGo. Nieobejrzane, reguły z
  pamięci: Google, Stack Overflow (captcha), Discord, ChatGPT, Facebook.
- Ambient YouTube podczas odtwarzania; koszt jego filtra.

## Runda z 24.12.2026: zrobione, zostało do sprawdzenia

Nagrywarka, rysowanie i edytor (tekstury Minecrafta), ustawienia w grupach,
strona „Aplikacje Leafy”, Ultra Leafy, menedżer zadań, Beat Studio wzorem FL
Studio i nowy montaż są gotowe. Niesprawdzone:
- Ultra Leafy na prawdziwym DRM: ile naprawdę oszczędza.
- Menedżer zadań: wstrzymanie i zakończenie z okna (tylko
  test jednostkowy na własnym procesie).
- Beat Studio: prawdziwy dźwięk (testy grają do atrapy `pw-cat`), nagrywanie
  klawiszami w trakcie. Pomysły: MIDI,
  automatyka parametrów, próbki przeciągane z Plików.
- Montaż: prawdziwy dźwięk przy odtwarzaniu, duże pliki 4K, NVENC, H.265 na
  GPU. Pomysły: klatki kluczowe, kilka ścieżek nakładek.
- Nagrywarka: prawdziwy dźwięk i mikrofon, kamera, strumień, HEVC.
- Edytor: zapis do paczki zasobów i wczytanie w grze, lasso, klonowanie.
- Fastfetch z listkiem: wpięcie w powłokę z ustawień sprawdzone testem (bash,
  składnia fish), nie w prawdziwej sesji Leafy.
- Ustawienia: strony po przegrupowaniu w wąskim oknie nieobejrzane.

## Najpierw (zgłoszone przez użytkowniczkę)
- **Galeria** (okno `leafy-app gallery`): ustawianie tapety i kursora z
  galerii oraz odtwarzanie filmów (przez mpv) niesprawdzone; przy otwieraniu
  zdjęcie zaczyna jako kwadratowa miniatura, zanim się wczyta; brak
  szczypania dwoma palcami.
- **Muzyka** (okno `leafy-app music` jest; zostało):
  - tekst: pobieranie z sieci (LRCLIB) — tylko za zgodą (wysyła tytuły);
    kliknięcie linii (przewinięcie utworu) niesprawdzone w nested;
  - smart shuffle sprawdzony na 3 utworach, nie na dużej bibliotece;
  - ~15 % CPU okna podczas grania (fala i korektor ~30 kl./s na CPU; było
    64–98 %): dalej można malować falę rzadziej albo na GPU;
  - **DAC: niesprawdzony na prawdziwej karcie** (tylko ALSA `null`): zajęta
    karta, głośność sprzętowa, powrót do PipeWire;
  - jasny motyw (tagi, okładki, tekst) nieobejrzany;
  - po zmianie utworu `playerctl` przez <1 s podaje starą pozycję;
- **Kolory** (HCT gotowe): Content i Fidelity biorą trzeci kolor z obrotu
  odcienia, nie z tabeli temperatury Google (drobna różnica); motyw dla
  GTK/Qt/kitty/Firefox (`themesync.rs`) z nowymi stylami niesprawdzony.

- **Pasek**: animacja modułów na pasku pionowym nieobejrzana.
- **Snapowanie**: XWayland nieobejrzane.
- **Tapety**: GIF i dodawanie własnego pliku przyciskiem nieprzeklikane.
- Schowek: obrazy nie trafiają do historii.
- Prawdziwa klawiatura: klawisze myszy, Super+V, Caps Lock (test e2e jest);
  „otwieraj aplikacje z ostatniej sesji” i reguły ładowarki tylko z testów.

## Parzystość z Glitter (ustawienia)
- Agent polkit jest (`polkitd.rs`); sprawdzone pytanie i anulowanie z
  prawdziwym polkitem, **przyjęcie hasła nie** (tylko test z udawanym
  pomocnikiem). Po zalogowaniu do Leafy sprawdzić zmianę strefy czasowej.
- Dźwięki: motyw XDG jest (`[sounds] theme`, domyślnie Ocean); brak:
  własny plik dla zdarzenia („Zmień…”), „Przywróć domyślne”.
  Zdarzenie bez źródła: `confirm`.
- Aplikacje: ikony na pulpicie, ukryte.
- Strony systemowe (`syspage.rs`) obejrzane, ale **żadna zmiana nie była
  wykonana naprawdę**: łączenie z Wi-Fi hasłem, DNS, VPN, ufw, Bluetooth,
  domyślne aplikacje, język systemu, czyszczenie, autostart (tylko DRM).
- Tryb gry.
- Logowanie: zdjęcie, tło, PIN/hasło, uśpij po bezczynności, Plymouth.
- Wygląd: pasek boczny po prawej, edytor paczki
  ikon i kształt ikon.
- Tapety: wybór, per motyw, paralaksa, efekty, pulsowanie z muzyką.
- Okna: podglądy Alt+Tab, rozmycie: szum, jasność, kontrast, nasycenie.
- Ekran: lustro wyjścia; `bar_bg`.
- Dźwięk: miksera per aplikacja nie ma (jak Glitter: pavucontrol).

## Inne
- Płynne przewijanie (`glide.rs`): sprawdzone kółko i rzut palcem
  (symulowane); touchpad i **Surface Pen niesprawdzone na sprzęcie**. Pióro
  przewija tylko okna Leafy (`leafy-*`), inne aplikacje dostają je jak dotąd.
  Szuflada tabletu: kółko płynne, nieobejrzane.
- Makra: nagrywanie i odtwarzanie prawdziwego wejścia niesprawdzone; Beat
  Studio: prawdziwy dźwięk i okna plików; Edytor filmów: przycinanie i
  przeciąganie ręką, podgląd w mpv; Sklep: prawdziwa instalacja.
- Nowe okna (szkicownik, wideo, sklep, studio, cut…) nieobejrzane w jasnym
  motywie.
- Tryb tabletu: split screen z ostatnich, bąbelki.
- CC: przewijanie arkusza.
- **RAM poniżej KDE Plasma**: pomiary i dalsze pomysły w `docs/RAM.md`
  (zostało: porównanie z Plasmą na tej samej maszynie).
- Pliki: montowanie i kosz na osobnym dysku niesprawdzone na prawdziwej
  karcie; menu kontekstowe palcem (przytrzymanie) nie istnieje; pasek postępu
  i „Anuluj” nieobejrzane przy długim kopiowaniu.
- `install.sh` (nowe: `leafy-app`, `leafyui-mimeapps.list`) nieuruchamiany.
- `LEAFY_DRAGSIM` zostaje jako narzędzie testowe (opis w `CLAUDE.md`).

## Niesprawdzone na prawdziwym sprzęcie
- libinput (touchpad, przyspieszenie), układ klawiatury i powtarzanie.
- Dźwięki: start sesji (tylko DRM), obudzenie po uśpieniu, ładowarka.
- Profil zasilania, NTP, strefa czasowa.
- Obrót na GPU, dmabuf, kursory, idle-inhibit (patrz `CLAUDE.md`).

## Po rundzie 27.12.2026 (niesprawdzone)
- Discord po zalogowaniu; `noends`, `noextras`, `nocomments` i ukrywanie AI w
  wyszukiwarkach; skrypt YouTube w Chromium; odtwarzacz mobilny po poprawce.
- Kółko myszy, zmiana pulpitu i dźwięki podłączania na prawdziwym ekranie.
- Emotka wstawiana w obce aplikacje bez `text-input` (idzie przez schowek).
- `winctl`: osobne pastylki na okno, nieobejrzane.
