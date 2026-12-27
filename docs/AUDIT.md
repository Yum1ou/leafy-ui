# Audyt LeafyUI względem GlitterUI (2026-12-22)

Porównanie z GlitterUI (Quickshell/QML + Hyprland, `docs/glitter-spec-103.md`).
Sprawdzane: testy (`cargo test --profile fast --workspace`) i podglądy
`--preview`. **Nie** sprawdzane: prawdziwy DRM/libinput/GPU na wolnym TTY,
PAM z prawdziwym hasłem, przełączanie VT.

## Naprawione w tej rundzie

### Błędy
- **Ekran blokady się zawieszał**: PAM brał globalny `Mutex` z hasłem, a
  callback rozmowy PAM blokował go drugi raz (deadlock). Teraz hasło idzie
  przez `appdata_ptr`, sprawdzanie działa w wątku i UI się nie zamraża.
- Ekran blokady był przezroczysty: okna sesji były czytelne wokół karty.
  Teraz jest pełne tło, zegar i data. Klawisze nie wyciekają do aplikacji.
  Kropki hasła są rysowane (znak „●” nie istnieje w foncie).
- Zablokowane modyfikatory (Alt/AltGr/Super) w aplikacjach: przechwycone
  puszczenie klawisza nie trafiało do klienta.
- Polskie znaki (ą, ł, ż…) nie wpisywały się w wyszukiwarce, notatkach,
  plikach, zadaniach, kalkulatorze ani filtrze muzyki (tylko ASCII).
- Dolny/prawy pasek z autoukrywaniem nie dawał się wysunąć.
- Kafelki docka wychodziły poza dock (układ liczony przed skanem aplikacji).
- Podwójne kafelki terminala, przypięte aplikacje, których nie ma w systemie.
  Przypięcia mają teraz alternatywy `firefox|zen|librewolf`.
- `pinned` docka zapisywał się do konfiguracji dwa razy (brak na liście
  znanych kluczy).
- `[keys]` w konfiguracji był parsowany, ale ignorowany. Teraz działa
  (`Super+X = spawn:…|launcher|search|close|focus:left|workspace|lock|power|
  settings|files|cc`).
- Super+Return uruchamiał na sztywno `foot`. Teraz `$TERMINAL` albo pierwszy
  zainstalowany terminal (kitty, alacritty, ghostty, wezterm, konsole…).
- „Wyloguj” w menu zasilania nic nie robił, brakowało „Uśpij”. Wynik
  wyszukiwania „Zablokuj” wołał `loginctl lock-session`, którego nikt nie
  słucha.
- Folder z wyszukiwarki i „Pliki” w ustawieniach uruchamiały niezainstalowany
  `leafy-files` zamiast wbudowanego panelu plików.
- `partial_cmp().unwrap()` w dekoracjach: NaN zabijał całą sesję
  (`panic = abort`).
- Brak przełączania VT (Ctrl+Alt+F1…F12) i obsługi pauzy sesji: po powrocie
  z innego VT ekran zostawał czarny. Teraz DRM i libinput są pauzowane
  i wznawiane. **Nietestowane na sprzęcie.**
- `assets/leafy.conf` rozjechał się z domyślną konfiguracją (inny font,
  refrakcja, brak przypięć). Test pilnuje teraz zgodności. Preset „default”
  też się rozjechał.
- `install.sh`: zła ścieżka ikony, konfiguracja tworzona przez `sudo`,
  brak części programów.

### Bateria i wydajność
- Pętla DRM budziła się co 8 ms (125×/s) także w bezczynności. Teraz budzi
  się na zdarzenia (wejście, klienci Wayland, IPC, vblank) i rzadziej
  w bezczynności (≤1 s; 100 ms przy otwartych oknach).
- Animowana tapeta: 30 kl./s zamiast 60, 12 na baterii, stop pod
  zmaksymalizowanym oknem. Wcześniej kontekst baterii i zakrycia nie był
  w ogóle wypełniany.
- Lista aplikacji odświeża się w tle przy otwarciu menu lub wyszukiwarki
  (nowe programy bez restartu sesji).

### Wygląd i zachowanie jak w Glitterze
- Kafelki docka na sprężynie (hover 1,14, wciśnięcie 0,86; Start 1,15/0,82;
  rosną od krawędzi ekranu). Wcześniej była natychmiastowa „lupa”.
- Menu zasilania z ikonami i „Uśpij”.
- **Język polski i angielski**: `[theme] language = auto|en|pl`, w Ustawieniach
  Język i czas → Język. `auto` bierze `LANG`. Przetłumaczone są: ustawienia,
  zasilanie, blokada, centrum sterowania, wyszukiwarka, kalendarz, daty
  (polska odmiana miesięcy), muzyka i edytor pasków.

## Runda 23.12.2026

### Protokoły i aplikacje (`leafy-compositor/src/protocols.rs`)
- `linux-dmabuf` (v4 z feedbackiem render node, inaczej v3): aplikacje GPU
  (Firefox, kitty, mpv, gry) renderowały na `llvmpipe`. W zagnieżdżonym
  trybie `eglinfo` pokazuje teraz Intel Iris, kitty rysuje przez dmabuf.
- `wl_output` z trybem i skalą, `wp_viewporter`, `wp_fractional_scale`,
  `wl_surface.preferred_buffer_scale` (`CompositorState::new_v6`): przy
  skali 1,5 kitty dostaje 180/120 i rysuje ostro w pełnej rozdzielczości.
- `cursor-shape` (kursory aplikacji z motywu), `xdg-activation` (link
  z innego programu przywraca okno, token ważny 10 s), `idle-inhibit`
  (film nie daje wygasić ekranu).
- Ukryte okna (zminimalizowane, inny obszar, wygaszony ekran) dostają
  `frame` raz na sekundę zamiast przy każdym odświeżeniu.

### Błędy
- `rotation = 90` zapisywało się bez cudzysłowu i przy odczycie było
  ignorowane: obrót gubił się przy każdym restarcie (`config.rs`).
- `--nested` wisiał (winit łączył się z własnym gniazdem) i rysował obraz
  do góry nogami.
- Na obróconym ekranie obszar zmian był liczony bez obrotu.
- Shader miniatur nie kompilował się (podwójne `#version`).
- Blokada: przez szkło karty prześwitywały okna i paski sesji. Teraz przy
  blokadzie okna nie są rysowane ani nie dostają klatek, powłoka maluje
  samą blokadę, a tło to rozmyta tapeta (szkło z suwaków).

### Wydajność
- Powłoka na GPU działa przy każdym obrocie (wcześniej obrócony ekran
  malował całą powłokę programowo i wysyłał ~20 MB na klatkę animacji).
- Rozmyty pulpit pod szkłem jest pamiętany (`BackdropKey` w `udev.rs`):
  bez nowych commitów klientów, ruchu okien i zmiany tapety nie jest
  renderowany i rozmywany ponownie (dawny punkt 3).
- Muzyka: jeden `playerctl --follow` zamiast procesu co sekundę; pozycja
  ekstrapolowana. Głośność: `pactl subscribe` zamiast `wpctl` co sekundę.

### Wygląd
- Alt+Tab pokazuje miniatury okien na żywo (jak ScreencopyView w Glitterze).
- Wyniki aplikacji w wyszukiwarce: te same ikony co dock i szuflada.
- Ustawienia na tablecie wypełniają ekran jak aplikacja Androida (bez
  kropek okna; zamyka gest wstecz).
- Nazwy folderów menu Start po polsku; panel muzyki bez ×.

## Runda 23.12.2026 (2): zrzuty, kursor, okna, X11

- **Zrzuty ekranu** (`screenshot.rs`, `shell/src/shot.rs`): wlr-screencopy
  (działa `grim`, także region), xdg-output; Print = cały ekran, Super+Print
  = zaznaczenie obszaru, kafelek w CC, `leafyctl screenshot [area]`. Plik w
  `$XDG_PICTURES_DIR/Screenshots`, PNG w schowku, karta podglądu z „Otwórz”
  / „Pokaż w plikach”. Własny koder PNG (`leafy-render/src/png.rs`).
- **Kursor jak w Glitterze** (`leafy-render/src/cursor.rs`, port
  `make_cursor.py`): wszystkie kształty, opcje wycięcia i ogonka, rozmiar,
  potrząśnięcie powiększa (CursorShake.qml), rozmycie ruchu, własny płaski
  PNG (system dodaje obrys i kolory motywu; „Użyj jako kursor” w galerii).
- **Okna** (`compositor/src/warp.rs`, `assets/shaders/warp.frag`): okno w
  ruchu rysowane do tekstury i nakładane shaderem. Galaretka przy
  przeciąganiu (`window_jelly`), poślizg po rzucie (`window_glide`,
  `decor.rs` `Glide`), otwieranie ze skalą, minimalizacja do ikony w docku:
  dżin (macOS) albo zmniejszenie (Android; zawsze w trybie tabletu), także
  przywracanie. Smuga rozmycia ruchu działa też dla okien w deformacji.
  Aplikacje CSD przesuwają/zmieniają rozmiar okna z własnej belki.
- **XWayland** (`compositor/src/xwayland.rs`): `[wm] xwayland = true` albo
  przełącznik „Aplikacje X11” w ustawieniach (domyślnie wyłączony: RAM).
  Włączanie/wyłączanie w locie, okna X11 jak zwykłe okna (ramka, fokus,
  animacje, ramki pomijane dla okien z własną dekoracją), menu X11 nad
  wszystkim. Brak: schowek X11↔Wayland.
- Wiele monitorów (`[monitor.NAZWA]`, hotplug), pióro Surface (tablet-v2).
- Aplikacje wbudowane w trybie tabletu omijają pasek stanu i belkę gestów;
  ikony zamiast „×”/„<”; Pliki po polsku; odmiana liczebników
  (`i18n::counted`).
- Nested: żądanie `leafyctl` od razu przerysowuje ekran.

## Nadal brakuje (kolejność wg wagi)

1. ~~Powiadomienia~~ (gotowe: `notifyd.rs`).
2. **Protokoły**: brak layer-shell (paski i nakładki innych programów),
   session-lock, pointer-constraints/relative-pointer (gry),
   pointer-gestures, presentation-time; schowek X11↔Wayland.
3. Tryb tabletu: split i bąbelki z Androida 17 (`docs/TABLET.md`).
   Ustawienia wielu monitorów w UI, tryb lustra.
4. Centrum sterowania: listy Wi-Fi i Bluetooth, wyjście audio, nie
   przeszkadzać, tryb samolotowy, kofeina, światło nocne. Strony Sieć
   i Dźwięk tylko uruchamiają `nm-connection-editor` i `pavucontrol`.
5. Dock: menu kontekstowe, przeciąganie i zmiana kolejności (przytrzymanie
   380 ms w Glitterze), „hot corners”.
6. Widok tekstu piosenki (`LyricsView` gotowy, niepodpięty; patrz CLAUDE.md).
7. Historia schowka, wybór tapety z podglądem, ikony na pulpicie, agent
   polkit, dźwięki systemowe, menu pada.
8. Tłumaczenia: oddzielne programy (`leafy-files`, `leafy-notes`, …) nadal po
   angielsku; część etykiet w edytorze pasków jest techniczna.
9. Skróty tylko z Super (bez Shift/Ctrl w akordach).
10. Profil `release` ma `opt-level = "z"` (rozmiar). Dla płynności lepszy
    3 albo 2. Do decyzji.
