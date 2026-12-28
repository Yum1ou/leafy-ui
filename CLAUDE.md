# LeafyUI – notatka do dokończenia pracy

Workspace w Ruście: kompozytor (Smithay 0.7) + powłoka. Stan: gałąź `wip` (WIP z archiwum + merge z `origin/main`), poprawki z audytu niezacommitowane, nic nie wypchnięte. Lista braków względem GlitterUI: `docs/AUDIT.md`.

## Zasady użytkowniczki
- Odpowiedzi po polsku, krótko. Pisz wprost, co sprawdzono, a czego nie.
- Oszczędzaj RAM/CPU/GPU/SSD, preferuj Rust. Interfejs po polsku i angielsku.
- Styl: Material 3 Expressive, Android 16/17, AxionOS, Caelestia shell, Dank Material Shell; sidebar ustawień jak Googlebook OS.
- Aktywne przyciski i suwaki: promień = wysokość × 0,3. Nieaktywne: w pełni okrągłe.

## Stan po rundzie 25–27.12.2026 (najnowsze, ma pierwszeństwo przed starszymi)
- Tiling i scrolling: `leafy-core/src/state/tile.rs`. Tiling = drzewo podziałów
  jak dwindle w Hyprlandzie (nowe okno dzieli używane, podział zostaje),
  scrolling = taśma kolumn jak w niri (widok jedzie tylko tyle, ile musi).
  `Shell::arrange_tiles` układa co tick (tanio), `Wm::hover` = fokus od
  wskaźnika nie przewija taśmy, `by_hand` = ręka ciągnie, sprężyna stoi,
  `lift/aim/drop_lifted` = przeciąganie okna, `pull_edge` = krawędzie.
  Super+lewy/prawy przycisk i Super+kółko: `Shell::{super_drag, super_wheel}`,
  trzy palce na touchpadzie: `swipe_*`. Wbudowane skróty wykonuje ta sama
  funkcja co własne (`run_binding(.., own)`), lista: `keys::BUILT_IN`.
  Bez pasków tytułowych: `[decor] tiled_bars = false` (`Decor::bare`).
- Priorytet: ananicy z CachyOS daje temu, co startuje greetd, nice 16 i dysk
  „idle”; `install.sh` dokłada `/etc/ananicy.d/leafyui.rules`,
  `proc::usual_disk_class` i `usual_priority` (aplikacje bez pożyczonego
  priorytetu).
- GPU na DRM: renderer bez `Capability::Fencing` (jeden kontekst; płot po
  każdej teksturze wysyłał osobną paczkę, ~25% czasu CPU w GL). Po minucie bez
  wejścia tapeta idzie 15 kl./s (`Shell::unattended`).
- **Runda 28.12.2026.** Muzyka: `core/src/mpv.rs` + `assets/music.lua` i
  `music-tail.lua` (okładki, tagi, crossfade), poziomy wizualizera z pliku, nie
  z `parec`. Efekty: `core/src/fx.rs`, okno `appwin/src/fx.rs`. DAC:
  `core/src/dacq.rs` (EQ tylko od fw 1.3.0). **Nie pisać do DAC-a użytkowniczki
  (hidraw).**
- Kolory muzyki wszędzie jak w widżecie: przyciski `secondary_container`, play
  `primary`, okładka zastępcza i włączone przełączniki `tertiary_container`.
  Sprężyna przycisków: `mediapop::Press` (dymek, CC, widżet).
- Dymki wypływają z paska: `morph::{emerge, grow}` + kotwice w `pop.rs`; klik w
  inny element paska podmienia dymek od razu (`bar_taps`, `leave_pop`).
- Oszczędzanie baterii: `core/src/saver.rs` (`[saver]`), każda część osobno.
- Zestawy emoji: `shell/src/emojiset.rs`. Widżety z dodatków: `drawn.rs`;
  zabawki: `toys.rs`. Spis dla autorów dodatków: `docs/ADDONS.md`.
- Bateria w stylu Material: `android_battery` z `UnifiedBattery.kt`: przy
  ładowaniu piorun (przy oszczędzaniu plus) stoi w miejscu dzióbka, nachodzi na
  koniec o 1/5 swojej szerokości i ma wycięty odstęp (glify E007–E00A). Ikona
  jest wtedy szersza: `android_battery_units`.
- Pióro i palce w aplikacjach: `App::{takes_pen, canvas, pen, finger}`
  (tablet-v2 w `host.rs`), dłoń pomijana 600 ms po piórze, obrót płótna w
  `draw.rs`. Animacje: `draw/reel.rs` (`leafy-app animate`, `.leafyanim`).
- Launcher Minecrafta: `craft/engine.rs` (pobieranie przez `curl --parallel` i
  `sha1sum`, Fabric, Modrinth, Java, konto, polecenie), `craft/mod.rs` (okno).
  Dane: `~/.local/share/leafy-craft`, nigdy `~/.minecraft`. Bez konta zawsze
  `--demo`. Prawdziwe pobranie: test `a_real_version…` z własnym
  `XDG_DATA_HOME` (~1 GB).
- Odinstalowanie: `assets/uninstall.sh` (przywraca poprzednie logowanie;
  `--keep-settings`). Próba tylko w maszynie wirtualnej.
- Skróty i podmiana klawiszy: `leafy_core::keys` (akcje, wbudowane skróty,
  `remap`), widok `appwin/src/keys.rs`; klawisz można nacisnąć albo wybrać z
  listy (`key_list`, `code_list`). Skróty i automatyzacje to strony Ustawień
  (`settings.rs`: `Guest`, `leafy-app keys|auto` otwiera Ustawienia), nie osobne
  aplikacje.
- Usuwanie aplikacji Leafy: wszystko poza Ustawieniami i Sklepem
  (`extras::{OWN, info, removed, inside}`). Wbudowana dostaje wpis
  `Hidden=true` w `~/.local/share/applications`, wraca bez kompilacji.
- Klik w docku: `Shell::dock_open` (przywołaj, przełącz, schowaj, dopiero potem
  uruchom); nowe okno = „Otwórz” w menu ikony.
- Menu zasilania i to z blokady/logowania rysuje `power::{paint_card,
  paint_button}`.
- Tapeta za szkłem rusza się w tempie `glass_fps`: `WallCache::draw_small` +
  `window_glass::wall_key`; stoi tylko pod pełnym ekranem albo oknem bez szkła.
- kitty: `symbol_map` na Nerd Font bez „Mono” (`themesync::icon_font`).
- Schowek i emotki: `shell/src/clipboard.rs` (Super+V, Super+kropka,
  `leafyctl open clips|emoji`): dwie zakładki, notatki w dwóch kolumnach.
  Wybór wkleja: `Action::{Insert, Paste}` → `clients.rs`. Nazwy emotek PL/EN:
  `assets/emoji-names.tsv` (Unicode CLDR). `SearchPanel::clips` już nie ma.
- Przeglądarka: `tidy.css` = opcje „ukryj…” (części `/* == nazwa == */`),
  `assets/youtube/` = dodatek ze skryptem strony (H.264, bez pauzowania w tle,
  mobilny YouTube); `side.css` + `bar/` = całość z boku, `sites.css` = strony.
  Discord dostaje Material przez własne zmienne CSS; po zalogowaniu
  nieobejrzany. Grupy kart ma sam LibreWolf, `chrome.css` robi z nich foldery.
  `overflow: hidden` na `.html5-video-container` (wysokość 0) = znikający film.
- Wi-Fi wyłączone: AOSP `ic_signal_wifi_off` (`iconfont::NO_WIFI`).
- Usługi z D-Bus: `session::announce` podaje im `WAYLAND_DISPLAY`/`DISPLAY`
  (bez tego portal GTK, czyli okna plików, nie wstaje); wybór portalu:
  `assets/leafyui-portals.conf`.
- `install.sh` po instalacji usuwa świeży klon (`only_a_clone`, `--keep`).
- Próby: `target/lt/b.sh` (przeglądarka w nested), `target/vm/vm.sh`.
- Ruch: `leafy_core::spring::set_motion` (sprężyna, kwadratowo, liniowo, własna
  krzywa 8 punktów, `[theme] motion, motion_curve, motion_speed`) działa w
  `Spring::eval`, więc na wszystkich animacjach sprężynowych; edytor krzywej =
  `settings::paint_curve`/`set_curve`. Własne wygładzania `exp`/`ease_*` w
  pojedynczych miejscach jeszcze go nie słuchają.
- Szkło: okna, dock, widżety i foldery mają jedno (`panel_glass(container,
  0.96)`, `homewidgets::card`). Nieaktywny kafelek CC ciemniejszy od panelu
  (`off_fill`), jak w Androidzie 17.
- CC w tablecie: krótki i długi panel z osobnymi kafelkami
  (`ControlCenter::set_short`, pliki `control-center{,-short}`), za długi się
  przewija (`scroll_by`). Co CC trzyma (`cc.drag`), idzie do niego zawsze
  pierwsze. Powiadomienia pod kafelkami: podbarwiony obszar z rogami 32 dp.
- Ikona autoobracania z AOSP android17 (`tools/icons/vd_autorotate.xml`,
  `iconfont::draw_android`). Nowe nazwy Material: `material-names.txt`.
- Belka gestów: `[theme] handle_width, handle_height, nav_height,
  handle_color, nav_color` (`tablet::set_look`).
- Recents (Android): pastylka aplikacji na rogu podglądu; miniatury rysuje
  kompozytor NAD powłoką, więc wszystko na nich wymaga `Thumb::hole`/`pill`.
  Nad CC miniatur nie ma (`window_thumbs`).
- Zegar: `leafy_core::clock` (plik wspólny dla okna, paska i CC), okno
  `appwin/src/clock.rs`, element paska `timer`. Budzik nie budzi z uśpienia.
- Ekran główny tabletu: `homefolders.rs` (style folderów), pasek siatki w edycji,
  `home_dock`. Emoji: `emojipad.rs`. Dolne zakładki aplikacji: `ui::nav_bar`.
- Dodatki: `docs/ADDONS.md`. Widżety pulpitu: `deskw.rs`. Ikony pulpitu:
  `desk.rs` (`desktop_size`, Ctrl+kółko). AI: klucze tylko w pliku 0600.
- Teksty: nowy napis dopisać do `i18n.rs` i 8 plików `assets/lang`.
- Makra klawiaturowe omijają powłokę (idą do aplikacji).

- Aplikacje dodatkowe: `leafy_core::extras::EXTRAS` (ai draw edit video cut
  record studio picker clicker cookie aim craft animate chess dino sandbox write sheet show vector pdf game). `install.sh` buduje
  `leafy-app` z cechą `base`; resztę Sklep („Aplikacje Leafy”) pobiera z
  GitHuba i kompiluje (`appwin/src/get.rs`, `leafy-app get|drop NAZWA`) do
  `~/.local/share/leafyui/apps/leafy-NAZWA`. `--all-apps` = wszystko naraz.
  Próba bez sieci: `LEAFY_SOURCE=folder`. Nowa aplikacja dodatkowa = cecha w
  `appwin/Cargo.toml` + ramię w `main.rs` + wiersz w `EXTRAS` i `BUILTINS`.
- Automatyzacje jak w iOS: tabele `WHEN`/`DO` w `leafy_core::automation`
  (`time 22:30 12345 > dnd on ⇒ volume 20`, `off ` = wyłączona), silnik
  `shell/src/auto.rs` + `Shell::run_step`, okno `appwin/src/auto.rs`,
  `leafyctl auto NAZWA`. Nowy krok = wiersz w tabeli, `run_step`, ikona.
- Krótki ↔ długi panel CC: `ControlCenter::blend` (wspólne kafelki jadą, nowe
  wchodzą w drugiej połowie), `grow_pull` = za palcem.
- Aktualizacje LeafyUI: `leafy_core::update` (`share/leafyui/commit` zapisuje
  `install.sh`; `daily` = jedno pytanie do GitHuba 45 s po starcie sesji DRM,
  najwyżej raz na dobę), powiadomienie → `leafy-app store update` →
  `leafy-app update` (`get.rs`: `install.sh --build-only`, potem
  `--install-only` przez pkexec). `[wm] update_check`. Próba w oknie:
  `LEAFY_UPDATE_SOON=1`.
- Szybka zmiana tapety: kolory z małej kopii (`png::load_tiny`), kompozytor
  najpierw pokazuje zgrubny obraz (`wallpic.rs`, klucz z `~`), a wybór z sieci
  od razu stawia miniaturę (`Walls::stand_in`).
- Tapety: żadnych malowanych kodem ani z AI (życzenie użytkowniczki). Wbudowane:
  `assets/wallpapers` (GNOME, KDE; autorzy w `CREDITS.md`), reszta z Wallhaven
  i repozytoriów, pobierana dopiero po wyborze.
- Pola w grupie: `Line::paint_joined`; przełącznik: `settings::paint_switch`.

- Mało zależności (życzenie użytkowniczki): co da się napisać krótko, piszemy
  sami. `install.sh`: `MUST` = dodatki zawsze budowane, LibreWolf domyślnie.
- Piaskownica: `appwin/src/{sandbox,jail,gate}.rs` (instalowanie w środku,
  przeciąganie plików w obie strony), `pkgs.rs`/`services.rs` = menedżery
  paczek i init innych dystrybucji.
- Przeglądarki: `leafy-browser/src/chromium.rs` = dwa rozszerzenia
  (`--load-extension`), szkło przez kolor-klucz (`glass_key`, `clip.frag`
  `u_key`). Nigdy nieuruchamiany Firefox dostaje gotowy profil
  (`first_profile` + `compatibility.ini`).
- PNG: `png::{inflate,deflate}` (miniz_oxide), limit = dokładny rozmiar
  obrazu. Tapeta zawsze z prostokątem źródła (`wallpaper_element`).
- Pakiet biurowy: `office.rs` (XML, zip, czcionki), `cells.rs` (silnik:
  formuły trzymane po angielsku z kropką; `stored`/`displayed` na język
  użytkowniczki), `sheet.rs` (okno). Menu i kolory: `kit::Popup`; wykresy:
  `kit::{lines, pie}`.
- Dokumenty: `docs.rs` (`Doc`, łamanie na strony `Pages`, docx/md), `write.rs`
  (okno; `Writer::on(doc)` = sam edytor tekstu, używany też w kształtach).
- Prezentacje, Wektory i PDF to jedno okno `board.rs` (`Kind`) nad kształtami
  z `canvas.rs` (własny rasteryzator `Paper`, litery z krzywych `Ttf::shape`).
  Pliki: `pptx.rs`, `svg.rs`, `pdfin.rs` (obiekty cudzych PDF-ów, `assemble` =
  nowy plik ze starych stron; `Source` = podgląd przez poppler, plik trzymany
  otwarty). Zapis PDF: `pdfout.rs`. `App::full` = okno na cały ekran.
- Leafy Login: `leafyui --login` (greeter dla greetd) = ekran blokady z
  `LockPanel.login` (`shell/src/login.rs`: `Mode::{Real,Preview,Edit}`, układ,
  PIN, listy); dane, sesje i rozmowa z greetd: `core/src/login.rs`; instalacja:
  `assets/login/login.sh` (własna kopia binarki, powrót do poprzedniego).
  W trybie logowania `login::on()` nic nie wolno uruchomić
  (`session::login_allows`). Podgląd: `leafyctl open login|login-edit`.
  Próba z atrapą: `GREETD_SOCK=… leafyui --nested --login`. **Nie uruchamiać
  `login.sh` na prawdziwym systemie.**
- Próba na „prawdziwym” ekranie (DRM + greetd) bez ruszania systemu: maszyna
  wirtualna w `target/vm` (QEMU, `vm.sh [leafconf]`, `q.py` = klawisze, dotyk,
  zrzuty; `r.py "polecenie"` = powłoka roota w środku; `share/` = binarki do
  podmiany). Tak znalezione błędy, których nested nie pokaże: klawisz Windows
  to `Super_L` (0xffeb), nie `Meta_L`; klatka na DRM musi czekać na GPU
  (`queue_buffer(Some(sync))`); pozycja bezwzględna z `position_transformed`.
- `sesslog.rs`: stderr sesji DRM w `~/.cache/leafyui/session.log` (poprzedni:
  `session.old.log`, do 1 MiB), także klatki dłuższe niż 60 ms.
- `[output] scale_chosen`: skala dobrana raz z gęstości ekranu
  (`output::fitting_scale`, Surface = 2). `install.sh` sam aktualizuje folder
  z GitHuba, zanim zacznie budować (`--as-is` = bez tego).
- Film na GitHub: `docs/media` (`.gitattributes` pomija go w archiwach).

## W toku: powiadomienia D-Bus (pauza przed restartem, 22.12.2026)
- Gotowe, kompiluje się: `leafy-core/src/dbus.rs` (własny klient D-Bus), `leafy-shell/src/notify.rs` (dymek i wiersz listy jak w Glitter), `leafy-compositor/src/notifyd.rs` (serwer `org.freedesktop.Notifications`, uruchamiany w obu backendach), lista w popupie zegara, gałka `LEAFY_PREVIEW_NOTIFS=1`.
- Szkło: `Glass.fade` (zanikanie warstwy) jest oddzielone od `opacity`. Szkło z tłem zakrywa ostre treści pod spodem, widać tylko rozmycie (CPU `software.rs` i GPU `gpu_shell.rs`).
- Testy powiadomień przechodzą; lista ma dynamiczne narożniki (ListRow jak w Glitter), menu zasilania bez ×, Escape je zamyka.
- Potem: kafelek „nie przeszkadzać” w CC, ustawienia `notif_lines`/`notif_max`/blokowanych aplikacji, dźwięk powiadomienia. Dalej plan z `docs/AUDIT.md` (CC jak w Glitter, dock, protokoły…).

## Ikony (23.12.2026)
- `[theme] icon_style = phosphor|material` + `icon_weight`; w ustawieniach jeden wybór „Ikony”: Phosphor Fill/Bold, Material Fill/Outline. Phosphor zostaje domyślny.
- Material Symbols Rounded (Apache-2.0, podzbiór, wght 500): `iconfont::material()` mapuje każdy glif Phosphor (test pilnuje kompletności). Styl globalny: `iconfont::set_style` w `Shell::new`/`tick`.
- Pasek w stylu Material: bateria i Wi-Fi z Androida 17 (`iconfont::android_battery`: AOSP `BatteryFrame` 24×13 + daszek; `android_wifi`: kropka i dwa łuki z `ic_wifi_3.xml` w `LeafyAndroid.ttf`, poziom z `/proc/net/wireless`). Jak dodać ikonę: `tools/icons/README.md`.
- Brak: stan oszczędzania baterii (żółty) czeka na power-profiles-daemon; podgląd `LEAFY_PREVIEW_ICONS=material`, `LEAFY_PREVIEW_MODE=light`.

## Szkło, ustawienia, wejście (23.12.2026, wieczór)
- Krawędź szkła (suwak „krawędź”) wszędzie: panele (`panel_glass`), okna
  (`window_glass.frag`: krawędź, refrakcja i rozszczepienie jak w panelach) i
  karty w środku (`crate::rim` → `Theme::rim`: szkło bez wypełnienia, sama
  krawędź; CC, ustawienia, powiadomienia, muzyka, widżety). Krawędź znika razem
  ze szkłem (`u_rim_a` = fade).
- Ikony Material: Wi-Fi i bateria z AOSP android17-release
  (`tools/icons/ic_wifi_3.xml`, `LeafyAndroid.ttf` przebudowany; bateria
  26,5×13, liczba dwukolorowa na granicy wypełnienia). Płytki ikon „Szkło”:
  ciemniejsze od docka.
- Ustawienia w oknie: pasek boczny stałej wysokości, przewijany (kółko,
  palec), wraca do otwartej strony; wąskie okno = suwak pod etykietą; teksty
  z „…”. Nowe opcje z Glitter: ramki okien (`[decor]`), powiadomienia, dock,
  tapeta, `[input]` (libinput w `udev.rs` `configure_libinput`, klawiatura w
  `clients.rs` `sync_keyboard_config`, przewijanie touchpada w `forward_axis`),
  `cursor_light`.
- Przeciąganie w nested bez myszy: `LEAFY_DRAGSIM="x,y,dx,dy,ms,delay_ms"`
  (kilka: `…;…`).
  Tak znaleziony błąd: ramka okna w deformacji (jelly) była wklejana bez
  skali (przy skali 2 pasek lądował w lewej ćwiartce) — `warp.rs` `draw_layer`.

## Aplikacje, ustawienia systemu, przewijanie (24.12.2026)
- Nowe okna `leafy-app`: `draw`, `edit`, `video`, `store`, `picker`,
  `clicker`, `studio`, `cut`, `cookie`, `aim` — wszystkie aplikacje Glittera
  są. Wspólne klocki: `appwin/src/kit.rs`. Nowa aplikacja = moduł + `main.rs`
  + `BUILTINS` (`apps.rs`) + `assets/leafy-X.desktop` + pętla w `install.sh`.
- Makra i klikacz: `compositor/src/macros.rs` (`leafyctl macro …`),
  Super+F6/F8/F9; próbnik: `Shell::shot.color`.
- `shell/src/syspage.rs`: wiersze ustawień z systemu (`RowKind::Sys(strona,
  numer)`): Sieć, Zasilanie, Aplikacje, Język, Prywatność, O systemie. Czyta
  wątek przy otwartej stronie; `hold` zamraża listę, gdy otwarty jest wybór
  lub pytanie. Tekst z pytania idzie przez `$LEAFY_ASK`, a hasło dalej tylko przez stdin.
  **Nie stukać w te strony w testach: to prawdziwy system.**
- `leafy-core/src/autostart.rs` (XDG, start tylko na DRM). `[wm] gap,
  workspaces, focus_follows, hot_corner`; `[theme] dnd` (kafelek w CC).
- `appwin/src/glide.rs`: płynne przewijanie wszystkich okien (kółko, rzut
  palcem/touchpadem/piórem). Aplikacje dostają kroki < 1 „ząbka” po 48 px i
  mają iść za nimi 1:1. Pióro nad oknem Leafy = palec (`pen.rs`, `finger`).
- Dotyk: `host.rs` od razu pokazuje wciśnięcie i trzyma je min. 170 ms.
- `ui::round_look`: promień, który przy wygładzaniu wygląda jak zwykły.
- Kalkulator bez ramki po bokach: `decor::edge_to_edge` + `sheet_clip`.
- Ikony Material: po pobraniu puścić `tools/icons/merge.py` (szwy w środku).
- `LEAFY_DRAGSIM`: przycisk 0 = palec, 1 = kółko (`dy` ząbków).

## Aplikacje twórcze, ustawienia, Ultra (24.12.2026, po północy)
- `leafy-core/src/appset.rs`: `PREFS` = ustawienia wszystkich aplikacji Leafy
  (strona „Aplikacje Leafy”, `[apps]` w configu, tylko różnice). Aplikacja
  czyta `kit::mine()`, a w `closing` zapisuje `kit::keep(…)`. Nowa opcja =
  wiersz w `PREFS` + tłumaczenie.
- Ustawienia: `GROUPS` w `shell/src/settings.rs` (nagłówki, zwijane grupy, 16
  stron). Każdy wiersz musi być w jednej grupie (pilnuje test). `leafy-app
  settings strona/Opcja` otwiera i rozwija właściwe miejsce.
- `leafy-core/src/ultra.rs`: Ultra Leafy (`[ultra] was` = poprzednie wartości),
  przełącznik i kafelek CC `ultra`. Bez rozmycia przebiegi blur na DRM są
  pomijane.
- `appwin/src/monitor.rs`: menedżer zadań (Ctrl+Esc). Nie kończyć w testach
  prawdziwych procesów.
- `appwin/src/record.rs` + `cast.rs` + `grab.rs`: nagrywarka (własne OBS);
  `cast::Encoder` = wybór kodera (VAAPI, NVENC, procesor), też w montażu.
- `appwin/src/draw.rs`, `raster.rs`, `mine.rs`: rysowanie i edytor wzorem
  Paint.NET, tekstury Minecrafta.
- `appwin/src/beat.rs` (silnik: `Song`, instrumenty, mikser, `Player`,
  `render`; 48 kHz stereo) i `studio.rs` (okno wzorem FL Studio: kanały, piano
  roll, playlista, mikser). Czas w tikach: krok = 12, takt = 192. Stare
  projekty i Glittera otwiera `from_glitter`. Dźwięk przez `pw-cat`, który
  działa tylko, gdy coś gra.
- `appwin/src/cut.rs`: `Over` = nakładki (obraz w obrazie, green screen),
  `Film::tail` + `Playing` = odtwarzanie w oknie (jeden ffmpeg: klatki do nas,
  dźwięk wprost do `pw-cat`), `stick` = przyciąganie, `waveform`.
- Testy w nested: atrapy `pw-cat`, `parec`, `playerctl` wcześniej w `PATH`.

## Wygląd, flagi, fastfetch (24.12.2026, południe)
- Krawędź szkła (`ui::pane` = `leafy_shell::pane`) ma każdy element: karty,
  przyciski, pastylki, klawisze i suwaki. Tak chce użytkowniczka (spójność).
- `ui::tools` = połączona grupa ikon z podpowiedzią pod kursorem
  (`paint_tip` w `host.rs`); jedna główna czynność na okno (`pill_button`
  wypełniony), z prawej. Kolory zestawów: `ui::tint(theme, i)` (HCT z akcentu),
  nie stałe RGB.
- `leafy-core/src/pride.rs`: easter egg z Glitter (5 kliknięć w wersję na
  stronie „O systemie”): paski w listku, motyw `pride`, 3 tapety w
  `wallpapers/pride`; „Przywróć zwykły listek” cofa.
- `leafy-core/src/fetch.rs` (`[fetch] logo, style, auto`; blok w `.bashrc`,
  `.zshrc` i `fish/conf.d`, działa tylko z `LEAFY_SESSION`) i
  `appwin/src/fetch.rs` (`leafy-app fetch`: listek z kropek, kołysanie).
- Rozmycie (`blur_step` … `soft`): zachodzące próbki, inaczej schodki.
- `Scene::clip_from` nie tnie tekstu na GPU: do cięcia glifu `iconfont::draw_part`.

## Ekran konsolowy i przeglądarki (24.12.2026, popołudnie)
- `shell/src/console.rs`: 7 układów (`LAYOUTS`, `[theme] pad_layout`): xmb,
  ps5, switch, wii, vita, carousel, ipod (sam styl menu, nie rysunek
  urządzenia). Super+G, przycisk Guide, róg ekranu, `leafyctl open
  console[-UKŁAD]`. Pokazuje tylko gry, ustawienia i zasilanie. Podgląd:
  `LEAFY_PREVIEW_CONSOLE=układ,kategoria,pozycja`. Ikony sieci i baterii
  wspólne z paskiem: `widgets::{network_icon, battery_icon}`.
- `library.rs`: gry ze Steam, Lutris, Heroic/Legendary i ROM-y (`SYSTEMS`:
  foldery, rozszerzenia, rdzenie RetroArch, emulatory; `[theme] rom_dir`).
  Czyta wątek przy otwarciu ekranu.
- `gamepad.rs` + `compositor/src/pad.rs`: pad z `/dev/input/js*`, tryb myszy;
  `freeze.rs`: wstrzymanie gry (SIGSTOP). W testach nie ruszać prawdziwych gier.
- `crates/leafy-browser`: przeglądarki w kolorach systemu, `[browser]`,
  `OPTIONS` = wiersze ustawień. Rodzina Firefoksa: `userChrome.css`,
  `userContent.css`, blok w `user.js` (bez dodatku z motywem, nic nie trzeba
  wybierać; wczytywane przy starcie przeglądarki). Chromium: flagi przy
  starcie (`dress`). `assets/sites.css` = Material 3 dla popularnych stron
  (`@kolor/krycie@` podstawia `fill`), `LAYOUTS` = układ kart, `ADDON` = mały
  dodatek z mobilnym YouTube (tylko LibreWolf, bo niepodpisany). LibreWolf
  zawsze podaje stronom jasny motyw, stąd kolory trzeba narzucać. Co zostało
  białe lub czarne, najszybciej pokaże `librewolf --marionette` i JS.
  Działa tylko na DRM (`allow`), w nested z
  `LEAFY_BROWSER_SYNC=1` — wtedy koniecznie z podmienionym `HOME`.

## Do zrobienia: `docs/TODO.md` (aktualizuj co rundę)

## Dźwięk, zasilanie, czas, okna (23.12.2026, noc)
- `leafy-shell/src/sysstate.rs`: stan systemu dla ustawień (wpctl: głośność,
  mikrofon, urządzenia; powerprofilesctl; timedatectl), czytany w wątku tylko
  przy otwartej stronie (`touch`), zmiany przez `change` → `take_commands`
  (powłoka: `Action::Spawn`, okno ustawień: `run_system`). Wiersze listowe w
  `ROWS` mają ładunek `LIST` (`list_rows`): urządzenia, zdarzenia dźwięków,
  aplikacje powiadomień (`cache/notification-apps`).
- `leafy-core/src/sounds.rs`: dźwięki Glitter syntetyzowane w Ruście (port
  `make_sounds.py`) do `cache/sounds-1/*.wav`, `pw-play`. `[sounds] enabled,
  volume, off`. `Shell::sfx(id)`; testy: `cfg!(test)` w powłoce,
  `sounds::silence()` w e2e (nic nie pisze do cache i nie gra).
- Zmaksymalizowane okno: odstęp = wcięcie elementów pływającego górnego paska
  (`window_gap`, `with_gap`, `Shell::max_area_of`), zaokrąglone
  (`Decor::max_gap`, `rounds_maxed`); pełny ekran i tablet bez zmian.

## Muzyka w oknie (23.12.2026, noc)
- `leafy-app music` (`appwin/src/music.rs`): panel `leafy_shell::music` z
  `windowed = true` (`layout_in`: wypełnia okno, przelewa się; wąsko =
  zakładki z samymi ikonami, mniejszy rząd przycisków). Powłoka:
  `open_music` uruchamia okno, `open_music_panel` = stary panel (podglądy).
- Odtwarzanie: jedno mpv na sesję (`$XDG_RUNTIME_DIR/leafy-mpv.sock`),
  kolejka = widoczna lista (`leafy-music.m3u`); stary sposób odpalał nowe mpv
  przy każdym kliknięciu (utwory grały naraz, „następny” nie działał).
- `leafy_core::media::Watcher` (wspólny `playerctl --follow`, też w
  kompozytorze), `Media.shuffle/repeat` z `{{shuffle}}`/`{{loop}}`.
- `proc::follow_lines`: `PR_SET_PDEATHSIG` (wcześniej każdy zabity
  kompozytor zostawiał `playerctl` i `pactl`, ~100 sierot = 1,1 GB).
- Host okien: kilka obszarów zmian (`damage` → do 4 prostokątów), dwa
  bufory na zmianę z długiem zmian (`spare`, `owe`), zawsze czeka na
  wywołanie klatki (ukryte okno: 1 kl./s). `LEAFY_APP_TIMING=1` loguje.
- Test w nested bez dźwięku: `$SP/cfgw/mpv/mpv.conf` z `ao=null`.

## Pliki, dźwięki, muzyka, pasek (23.12.2026, późny wieczór)
- Pliki: przyciski połączone w grupy jak moduły paska (`Seg`, odstęp 3u,
  wewnętrzny promień motywu); pasek boczny = karty jak w ustawieniach
  (`side_rows`: miejsca, kosz, dyski; kółka z pastelową ikoną; przewijany);
  krawędź szkła (`rim` → `Theme::rim`) na każdej karcie i przycisku.
  Dyski jak w Glitter: `parse_drives` (lsblk -J, filtry Glittera; btrfs →
  `/`), okno: wątek `lsblk`, `udevadm monitor` → odśwież, montowanie i
  wysuwanie `udisksctl` (`--no-user-interaction`). Montowania nie testowano.
- `Scene::push_text` tnie glify do `clip` (wcześniej ścieżka w Plikach
  wychodziła na przyciski: zły `x` z `text.layout` w `paint_crumbs`).
- Dźwięki: motyw XDG (`[sounds] theme = auto|ocean|freedesktop|leafy|…`,
  `sounds::themes/resolve/sound`, dziedziczenie `Inherits` + freedesktop),
  wybór „Motyw dźwięków” w ustawieniach (odsłuch przy zmianie).
- Muzyka: tekst zamiast okładki (`MusicPanel::view` = `LyricsView`,
  przycisk obok serca, `lyrics_mix`), surowy `.lrc` obok utworu;
  smart shuffle (`smart_order`, cykl wył. → losowo → smart → wył.; kolejka
  przez IPC `playlist-clear` + `loadlist … append/insert-at`; IPC czeka na
  odpowiedzi, bo mpv przerywa `loadlist` po rozłączeniu; przy wyjściu ze
  smart najpierw `shuffle=false`, 400 ms, potem kolejność — mpv-mpris
  odtasowuje sam). Przyciski transportu jednakowe jak w Glitter.
- Pasek: priorytety widżetów wg rodzaju (`layout::default_priority`:
  wizualizer 15, tytuł 25, zegar 80, tray 90); strefy boczne nie wchodzą
  pod wyśrodkowany zegar (`drop_below`). Zwinięty wizualizer nie rysuje
  kresek 1 px.
- `LEAFY_DRAGSIM` przyjmuje kilka gestów rozdzielonych `;`.
- Pamięć (`docs/RAM.md`): czcionki parsowane leniwie (fontdue rozkłada
  wszystkie glify od razu: Phosphor ~8 MB na grubość), wbudowane przez
  `load_font_static` bez kopii; `leafy_core::mem::lean()` (M_ARENA_MAX=2) w
  obu `main`, `mem::trim()` po tapecie i skanie biblioteki. Okno: ~53 → ~22
  MiB PSS, kompozytor 142 → 109.

## Przegląd kodu (23.12.2026, noc)
- `leafy_core::fsio`: jedyne miejsce na zapis, kopiowanie, przenoszenie i
  kosz. `save` (cały plik albo nic, zachowuje dowiązania i prawa), `copy`
  (nie w głąb siebie, sprząta po błędzie), `relocate` (na inny dysk: kopia,
  potem usunięcie źródła), `trash` (specyfikacja freedesktop, na innym dysku
  `.Trash-UID`), `erase_trashed`. Nie używać gołego `fs::rename`/`fs::write`
  na plikach użytkowniczki.
- Pliki: wklejanie i archiwa to `Job` na wątku (`paste_job`/`archive_job` →
  `run` → `job_done`); `refresh` trzyma zaznaczenie po ścieżce i nie czyści
  statusu; rozpakowanie zawsze do nowego folderu; `tar` dostaje `./nazwa`.
- Muzyka: `mpv::play` podmienia kolejkę w działającym mpv (zostają losowanie,
  powtarzanie, głośność), nowe mpv tylko gdy żadne nie działa.
- Blokada: jedna próba PAM na hasło (`leafy-lock`, gdy jest, inaczej `login`).
- Testy w nested: w konfiguracji testowej `[sounds] enabled = false`.
- Materiały (źródła Glitter, zrzuty): `~/Leafy/materialy`.

## Galeria, pliki, kolory, polkit (23.12.2026, noc)
- `appwin/src/gallery.rs`: galeria jako okno (`leafy-app gallery [PLIK|FOLDER]`),
  miniatury w `cache/gallery-2`; `assets/leafyui-mimeapps.list`.
- `fsio::Progress` + `copy_with`/`relocate_with`: postęp i anulowanie zadań w
  Plikach; `Job::Restore/Erase`, menu kontekstowe i przeciąganie w
  `appwin/src/files.rs`.
- Muzyka: plakietka formatu, głośność (`cache/music-volume`), płynna lista.
- Kolory: `leafy-core/src/hct.rs` (CAM16/HCT, `accents` = do 4 kolorów z
  obrazu), `color::Variant` = 9 stylów Androida, `Tweaks` = suwaki.
  `[theme] scheme, accent_index, vividness, bg_saturation, bg_lightness,
  amoled`; stare `variant`/`expressive` są czytane i pomijane. Mocha dosłowna
  tylko dla `#cba6f7` + `tonal_spot` + ciemny, bez zmian suwaków.
  Ziarno zawsze z `leafy_shell::accent::seed(config)` (kolory tapety w
  `cache/accents-1`, klucz: ścieżka, czas, rozmiar).
- Ustawienia: wiersz `Choice` z ≥3 wartościami otwiera listę
  (`appwin/src/pick.rs`, `settings::choices/choose`: wartości z obejścia
  `adjust` w kółko; test pilnuje, że każdą da się wybrać). `Swatches` = kolory.
- Polkit: `compositor/src/polkitd.rs` (agent + rozmowa z
  `polkit-agent-helper-1` przez gniazdo albo setuid), okno `shell/src/auth.rs`.
  Test w nested: `LEAFY_POLKIT_PID=<pid>` rejestruje agenta tylko dla jednego
  procesu, a ten wywołuje `pkcheck --process $$ --action-id …
  --allow-user-interaction`. Podgląd: `LEAFY_PREVIEW_AUTH=1`.
- Ścieżka CPU powłoki (`ShellOverlay::element`) maluje w pikselach wyjścia
  (`scale`) i kładzie rozmycie tylko pod szkłem.
- `LEAFY_DRAGSIM`: siódma liczba = przycisk (273 = prawy).

## Muzyka, pasek, snapowanie (24.12.2026)
- Biblioteka: `music::scan_folder` czyta same tagi (FLAC, MP3, M4A), pamięta je
  w `cache/library-1` (2012 utworów: 123 s → 4 s, potem 0,02 s), idzie za
  dowiązaniami. Miniatury okładek: `shell/src/covers.rs` (`cache/covers-small`,
  tylko widoczne wiersze, 72 w pamięci).
- `appwin/src/dac.rs`: urządzenia ALSA, `judge` = czy bit-perfect
  (`SoundPath`), `[sounds] music_device` = granie prosto na kartę (mpv
  `audio-device=alsa/hw:…`, `pactl suspend-sink`). Przycisk obok głośności.
  Przy przejściu na DAC głośność systemu jest wliczana w naszą (nigdy nagle
  głośniej). Tag o głośności celowo nie istnieje.
- Okno Muzyki < 560 px (`NARROW`): sam odtwarzacz, biblioteka na drugiej
  stronie (`MusicPanel::page`). Odtwarzacz = jeden wyśrodkowany blok (`lift`).
- Tekst: linie bez znaczników słów dostają je z sylab (`guess_words`).
- Moduły paska: `shell/src/barfx.rs` (pojawianie, zmiana długości, znikanie;
  malarz bierze `bar.fx.shown()`, kliknięcia nadal z `resolved`). Pasek układa
  się od nowa przy zmianie tytułu (`song_measure`).
- Snapowanie, maksymalizacja, przywracanie: `Morph` w `warp.rs`; podgląd strefy
  `Decor::preview`.
- `LEAFY_SLOWMO=8`: pasek i okna 8× wolniej, do oglądania klatek z `grim`.
- Tapety: okno `appwin/src/walls.rs` (miniatury `cache/walls`, z sieci jedna
  pobrana naraz), filmy i GIF-y `compositor/src/wallpic.rs` (ffmpeg, 24 kl./s,
  stoją pod zmaksymalizowanym oknem). Listy w ustawieniach: `appwin/src/pick.rs`.

## Drobne funkcje Glitter (24.12.2026, noc)
- `[wm] hot_corner{,_tr,_bl,_br}`, `hot_command`: cztery rogi ekranu.
- `[access] filter, zoom, mouse_keys`: `compositor/src/access.rs`. `Lens` =
  jeszcze jeden przebieg nad gotową klatką (kopia do tekstury, shader), tylko
  gdy filtr albo lupa są włączone; zrzuty ekranu też są przefiltrowane.
  Klawisze myszy (Super+F7, Esc kończy) idą przez `App::fake` jak makra.
- `[auto] rule1…, restore`: `shell/src/auto.rs` (`time 22:30 > dnd on`,
  `plug > POLECENIE`, `app firefox > …`), lista aplikacji w
  `cache/last-session`, otwierana tylko na DRM.
- Schowek: historia 30 tekstów tylko w pamięci (`Shell::clips`,
  `App::poll_clipboard`), pomija hasła z menedżerów haseł; Super+V albo
  pastylka na pasku otwiera ją w `clipboard.rs`.
- Moduły paska `caps` i `clips` mają długość 0, gdy nie ma czego pokazać;
  `[wm] bar_chips` = już raz dodane do starego paska.
- Prawy przycisk na ikonie w doku i Start: `Shell::icon_menu` (rysuje
  `drawer::paint_menu`). „Odinstaluj” tylko otwiera pytanie w Sklepie.
- Za długi tytuł na pasku najpierw się skraca (`layout::squeeze`), dopiero
  potem coś znika.

## Dymki i wyszukiwarka (24.12.2026, noc)
- `shell/src/osd.rs`: dymek głośności, jasności, Caps Locka i mikrofonu
  (`OsdKind`), suwak da się chwycić. Klawisze XF86 (głośność, wyciszenie,
  mikrofon, jasność, odtwarzacz) obsługuje początek `Shell::key`
  (`osd::media_key`), działają też na blokadzie. Podgląd bez zmiany czegokolwiek:
  `leafyctl osd volume|brightness|caps|mic 0..100`.
- `[wm] search_edge = left|right|top|bottom|off` (uchwyt przy krawędzi jak w
  Glitter), `search_at = auto|top|middle|bottom`: `search::Place`. Liczba
  wyników = tyle, ile się mieści. `leafyctl search "tekst"` otwiera z tekstem.
- `leafy-apps/src/units.rs`: „5 cm na cale”, „100 zł na euro” (kursy raz na
  dobę do `cache/leafyui/rates.tsv`). `cache/app-uses`: częściej używane wyżej.
- Szukanie plików idzie poziomami (maks. 2 s); dawniej zamknięcie panelu w
  trakcie wyłączało je do końca sesji (`file_busy`).

## Tryb tabletu jak Android 17 — stan w `docs/TABLET.md`
Gotowe: pasek stanu, belka gestów, szuflada (A–Z i kategorie), recents w 3
stylach z miniaturami na żywo, klawiatura ekranowa. Dalej: split, bąbelki.

## Szkło i okna (23.12.2026)
- GPU: tekstura rozmycia (`GlassBlur::tex_d`) nie miała filtra, więc GL
  próbkował czerń i panele na GPU wychodziły ciemne i nieprzezroczyste.
  Teraz `gpu_shell` ustawia LINEAR przy wiązaniu. Podgląd GPU =
  CPU; `LEAFY_GPU_DUMP_BD=plik.png` zrzuca to, co szkło próbkuje.
- Szkło pod oknami (`window_glass.rs`) i ramki bez rozmycia biorą gęstość z
  suwaków (`Theme::glass_coverage`); kitty dostaje ten sam kolor i krycie
  (`themesync.rs`). Domyślne krycie szkła 0,55 jak `glassAlpha` w Glitter.
- Paski tytułowe: kurczenie (compact) i chowanie (autohide przyciągniętych
  okien) jak w Glitter, ale płynnie (`Decor::tick_frames`, `frame_target`).

## Protokoły, obrót, wydajność (23.12.2026) — szczegóły w `docs/AUDIT.md`
- `protocols.rs`: dmabuf, viewporter, fractional-scale, cursor-shape,
  xdg-activation, idle-inhibit; `update_surface_outputs` po każdym dispatchu.
- Obrót: w klatce wszystko w przestrzeni po obrocie `(fw, fh)`; tylko damage
  bufora DRM w orientacji trybu. GPU shell bierze `frame.projection()`.
- `udev.rs` `BackdropKey`: rozmycie pulpitu tylko przy zmianie pod powłoką.
- Test w Hyprlandzie: `XDG_CONFIG_HOME=… ./target/fast/leafyui --nested`
  (gniazdo `wayland-leafy-1`), zrzut `grim -g` z geometrii z `hyprctl clients`.
- Nietestowane na prawdziwym DRM: obrót na GPU, dmabuf, kursory, idle-inhibit.

## Zrzuty, kursor, okna, X11 (23.12.2026) — szczegóły w `docs/AUDIT.md`
- Zrzuty: `screenshot.rs` (wlr-screencopy, odczyt klatki) + `shell/src/shot.rs`.
- Kursor: `leafy-render/src/cursor.rs` (rysunek), `compositor/src/cursor.rs`
  (potrząśnięcie, cache, własny PNG).
- Deformacja okien: `compositor/src/warp.rs` + `assets/shaders/warp.frag`.
  Okno w deformacji: shell pomija jego ramkę (`Decor::warped`), kompozytor
  rysuje ramkę (`decor::paint_one`) i powierzchnie do tekstury.
- XWayland: `compositor/src/xwayland.rs`, własna pętla `EventLoop<App>`
  (udev: źródło na jej fd; nested: dispatch w pętli).
- Test animacji w nested: `grim -t ppm` (PNG trwa ~1 s), `leafyctl window
  minimize|restore`. Render CPU w nested jest wolny przy dużych panelach;
  `LEAFY_GPU_BACKDROP=1` daje ścieżkę GPU jak na DRM.

## Widok tekstu piosenki (podpięty 23.12.2026; poniżej stary plan, punkty 1–5 i 8 zrobione)
Wymaganie: przycisk pokazuje tekst **zamiast okładki**; tekst wyśrodkowany; u góry i dołu gradient z bluru; bardzo płynna animacja; word by word.

### Gotowe (z testami)
- `leafy-render/src/text.rs`, `atlas.rs`: `layout_blurred`, `blur_coverage`, `TextQuad::slice`, cache na HashMap; blur od 4 px liczony w połowie rozdzielczości. Glify stoją na całych pikselach.
- `leafy-shell/src/lyrics.rs`: parser (zwykły tekst, LRC, LRC ze znacznikami słów) i `LyricsView` (`set`, `tick`, `paint`, `scroll`, `line_at`, `start_of`, `sleep`, `is_moving`). Testy obejmują parser, zawijanie, podświetlenie i zegar. `paint` obejrzany w oknie muzyki (nested, skala 2: linie, rozmycie, słowo po słowie); nie sprawdzono jasnego motywu ani panelu powłoki.
- `iconfont.rs`: `glyph::QUOTES` na przycisk.
- `leafy-core/src/media.rs`: playerctl podaje mikrosekundy, teraz zamieniane na sekundy.
- `shell.rs`: `seek_command()` → `playerctl position N` (`playerctl seek` nie istnieje).

### Do zrobienia (`LyricsView` nie jest nigdzie podpięty; panel nadal ma starą małą kartę tekstu)
1. `music.rs`, układ: usuń kartę `lyrics` i `layout_for_lyrics(has_lyrics)`; okładka zawsze 268u. Dodaj przycisk tekstu obok serca (zwęź `now`) i obszar tekstu w miejscu okładki, na szerokość karty odtwarzacza. Aktywny przycisk: `primary_container`, promień 0,3 × wysokość.
2. `MusicPanel`: dodaj `LyricsView`, `lyrics_open` i sprężynę `lyrics_mix`. Przejście okładka↔tekst przez `Scene::fade_from` / `transform_from`.
3. Źródło tekstu: `sidecar_lyrics` ma przekazywać surowy plik do `Lyrics::parse`, bo dziś gubi znaczniki czasu. Użyj też `media.lyrics`. Wołaj `set` tylko przy zmianie utworu.
4. `MusicHit`: dodaj `Lyrics` (przełącznik) i `LyricLine(i)`; klik w linię → `seek_command(start_of(i))` oraz aktualizacja `media.position` i `progress`.
5. `shell.rs`: `tick` widoku przy `music.tick`; `sleep` po ukryciu; kółko nad tekstem → `LyricsView::scroll`; popraw `music_layout()`. Warunek animacji (przy `wave_amp`): pełne odświeżanie, gdy tekst jest widoczny i muzyka gra, `lyrics_mix` się rusza albo `is_moving()`.
6. Podgląd: gałka `LEAFY_PREVIEW_LYRICS=1` w `leafy-compositor/src/main.rs` i przykładowy `.lrc` ze znacznikami słów. Obejrzyj: środek słowa, brak tekstu, skala 200 %, jasny motyw, rozmycie u góry i dołu.
7. Zaktualizuj testy panelu (`nothing_overlaps_…`, `painting_stays_inside_…`) i dodaj test malowania tekstu.
8. Teksty „No lyrics for this song” itd. przez `leafy_core::i18n::t("…")` (tłumaczenie „No lyrics for this song” jest już w tabeli).

## Znane braki
- Sprawdzane tylko headless: brak testu na prawdziwym DRM/libinput/GPU.
- Lista muzyki przewija się całymi wierszami.
- Tekst tylko z pliku `.lrc`/`.txt` obok utworu; brak pobierania z sieci (np. LRCLIB).

## Tłumaczenia
- `leafy_core::i18n::t("English text")`: klucz to angielski tekst, brak tłumaczenia → angielski.
- Tabela `PL` w `crates/leafy-core/src/i18n.rs` musi być posortowana (pilnuje test).
- Język: `[theme] language = auto|en|pl`; `auto` = `LANG`, ale tylko w binarce (`init_from_env`), więc testy zawsze widzą angielski.
- Tłumacz w miejscu rysowania albo w funkcjach etykiet, nie w identyfikatorach (np. etykieta OSD „Volume” jest porównywana).

## Komendy
```sh
cargo build --profile fast -p leafy-compositor   # szybki build do testów (./target/fast/leafyui)
cargo test --profile fast --workspace
cargo build --release -p leafy-compositor
LEAFY_PREVIEW_MUSIC_REAL=1 LEAFY_PREVIEW_COVER=okladka.png ./target/release/leafyui --preview out.png
```
Podgląd czyta muzykę z `$HOME/Music`; pozostałe gałki: `grep -rn LEAFY_PREVIEW_ crates`.
