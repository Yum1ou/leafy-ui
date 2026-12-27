# SPEC — GlitterUI (glitter(103)) → LeafyUI 1:1

Źródło prawdy: `~/Leafy/materialy/glitter(103).tar.gz` (rozpakowane do `/tmp/spec103`),
92 pliki QML, `yumi/quickshell/desktop/Theme.qml:107`:
`uiVersion: "1.7.0 (build 2026-11-27 19:03)"`.
Metodologia: `grep -n` + czytanie plików QML103. Każda liczba poniżej = plik+linia.
Pleamar etap1(21) NIE jest źródłem dla tej specyfikacji (tylko historia portu).
Data_konwencje: `(a)` stała w kodzie, `(b)` domyślne ustawienie Theme/Settings, `(c)` zachowanie/animacja,
`(d)` niepewne — wymaga weryfikacji na żywym Quickshellu/Surface.

---

## 1. Theme — wspólna geometria i domyślne ustawienia (`Theme.qml`)

| Co | Wartość | Źródło | Typ |
|---|---|---|---|
| `floatGap` | **5** | Theme.qml:110 `readonly property int floatGap: 5` | a |
| `radius` (zewnętrzny) | **18** (`sharp ? 0 : 18`) | Theme.qml:113 | a |
| `innerRadius` (styk segmentów) | **6** (`sharp ? 0 : 6`) | Theme.qml:114 | a |
| `barH` | **38** (taskbar: 54) | Theme.qml:71 `taskbar ? 54 : 38` | a |
| `barSpace` | `barH + floatGap*2` = **48** | Theme.qml:75 | a |
| `glassAlpha` | **0.55** | Theme.qml:40; `glass()` Theme.qml:693–698 (min. alpha 0.45) | b |
| `blurSize` | 5 | Theme.qml:43 | b |
| `blurNoise` | 0.0117 | Theme.qml:45 | b |
| `blurBright` | 0.82 | Theme.qml:47 | b |
| `blurContrast` | 0.89 | Theme.qml:48 | b |
| `blurVibrancy` | 0.2 | Theme.qml:49 | b |
| `blurVibDark` | 0.0 | Theme.qml:50 | b |
| `blurPasses` | 2 | Theme.qml:51 | b |
| `blurXray` | false (blur tylko tapety) | Theme.qml:52 | b |
| `lightTint` | 0.0 | Theme.qml:53 | b |
| `wsCount` (pulpity) | 3 | Theme.qml:59 | b |
| `dockAlign` | `center` (start\|center\|end) | Theme.qml:60 | b |
| `dockPos` | `bottom` | Theme.qml:61 | b |
| `barPos` | `top` | Theme.qml:62 | b |
| `dockAutoHide` | true | Theme.qml:63 | b |
| `taskbar` | false | Theme.qml:64 | b |
| `dockLabels` | false | Theme.qml:65 | b |
| `dockWide` | false | Theme.qml:66 | b |
| `startPos` | `end` | Theme.qml:67 | b |
| `barBackdrop` | false | Theme.qml:68 | b |
| `dockAnim` | `spring` (spring\|mac\|lift\|none) | Theme.qml:77 | b |
| `searchEdge` | `left` | Theme.qml:76 | b |
| `notifMax` | 8 | Theme.qml:80 | b |
| `clipMax` | 15 | Theme.qml:100 | b |
| `iconShape` | `circle` | Theme.qml:82 | b |
| `barVisualizer` | true (4 kreski) | Theme.qml:84 | b |
| `musicWave` | true | Theme.qml:38 | b |
| `easeDecel` | `[0.05,0.7,0.1,1.0, 1.0,1.0]` | Theme.qml:88 | a |
| `easeAccel` | `[0.3,0.0,0.8,0.15, 1.0,1.0]` | Theme.qml:89 | a |
| `easeStd` | `[0.2,0.0,0.0,1.0, 1.0,1.0]` | Theme.qml:90 | a |
| `durFast` / `durBase` / `durSlow` | **120 / 240 / 400** ms | Theme.qml:91–93 | a |
| `fontFamily` | `Google Sans` | Theme.qml:105 | b |
| `sharp` | false (0 = brak zaokrągleń) | Theme.qml:111,113–114 | b |
| `frameShadow` | false | Theme.qml:124 | b |
| `batterySaver` | false | Theme.qml:97 | b |
| `tabletMode` | false | Theme.qml:103 | b |

Paleta domyślna (paletteIndex 0) — Catppuccin Mocha, Theme.qml:166–171:
`base #1e1e2e, mantle #181825, crust #11111b`, akcenty:
`#cba6f7 #f5c2e7 #89b4fa #94e2d5 #a6e3a1 #fab387 #f38ba8` (accentIndex 0 = `#cba6f7`).
`glass(c)` (Theme.qml:693): alpha = `max(0.45, glassAlpha)` = przy domyślnym 0.55; przy `lightTint>0`
miesza kolor z jasnym akcentem. **Brak rim/mirror/highlight** — to nie jest „liquid glass”.

Różnica vs Pleamar etap1(21) (tylko ciekawostka): tam Seg/dock miały własne lokalne liczby
(dock r31, tint 55%, shadow 0,6,18,38%) zamiast wspólnych `Theme.radius/innerRadius/floatGap`.
W QML103 wszystko idzie przez Theme — to jest wzorzec do kopiowania w Rust (jedne stałe, nie per-widżet).

## 2. Bar / segmenty (`Bar.qml`, `Seg.qml`)

- Okno paska: `anchors { top: !barBottom; bottom: barBottom; left/right: true }` (Bar.qml:11–16),
  `implicitHeight: Theme.floatGap + Theme.barH + 40` = **5+38+40 = 83** (Bar.qml:21) — okno sięga krawędzi,
  pasek jest w środku przesunięty o `floatGap`, żeby cień nie był ucinany.
- Rezerwacja miejsca: `exclusiveZone: Theme.barH + Theme.floatGap*2` = **48** (Bar.qml:24, pomijana gdy taskbar+autohide).
- Wnętrze: `anchors.left/rightMargin: Theme.floatGap (5)`, `topMargin: 5`, `bottomMargin: 5 - hideOff`, `height: Theme.barH (38)` (Bar.qml:86–88).
- Segment (`Seg.qml:9–14`): wysokość `Theme.barH`; rogi: **pierwszy/ostatni = Theme.radius (18)**,
  **wewnętrzne (styk) = Theme.innerRadius (6)** — dokładnie zasada „pastylki obok siebie mniej zaokrąglone tam, gdzie się stykają”.
  Animacja zmiany rogu: 200 ms OutBack (Seg.qml:16–19). Cień segmentu: parasol 10, offsetY 4, strength 0.7 (Seg.qml:22).
- Feedback segmentu (Seg.qml:27–42): `press` spring **spring 6 / damping 0.3 / epsilon 0.002** (Seg.qml:32);
  skala: `xScale 1-0.045*press`, `yScale 1-0.08*press` (Seg.qml:33);
  warstwa stanu: accent, opacity **hover 0.07 / pressed 0.18**, animacja opacity 110 ms (Seg.qml:41–42).
- Wejście segmentu (Seg.qml:51–55): opacity 0→1 (260 ms, easeDecel) + scale 0.82→1 (380 ms, OutBack, overshoot 1.3); `playIn()` przy widoczności/utworzeniu.
- Wewnętrzne elementy Bar.qml (przykłady, dokładne linie):
  - kropki pulpitów: aktywny **26×12 r6**, nieaktywny **12×12 r4**, animacja radius 180 ms (Bar.qml:171–177), spacing row 7 (Bar.qml:158);
  - przyciski okien (traffic light): **14×14, radius Theme.r(7)**, hover scale 1.18 / press 0.8, spring 5/0.28/eps 0.002 (Bar.qml:44–57);
  - miska-kolor/ikony zakładek 24×24 r7 (Bar.qml:217), zakładka zegara `clockRow.implicitWidth + 34` (Bar.qml:242), kropka notif **7×7 r3.5** (Bar.qml:252–254);
  - muzyka w pasku: `min(254, songRow.implicitWidth + 34)` (Bar.qml:275), okładka **26×26 r8** (Bar.qml:285–287), tytuł max 170 (Bar.qml:309),
    wizualizer **4 kreski 3 px szer., wysokość zależna od poziomu** (Bar.qml:327–336: `4 + lv*16`);
  - status: `statusRow.implicitWidth + 30` (Bar.qml:361), ikona baterii **30×38** (Bar.qml:382–383).
- Tryb taskbar: `barH 54`, dock i pasek w jednej linii na dole; `hideOff` 0 / 28 / 48 wg `dockLevel` (Bar.qml:90),
  spring 3.4/0.3/eps 0.3.
- Opcjonalne pełne tło `barBackdrop`: wysokość `barSpace`, rogi tylko od strony ekranu (Bar.qml:70–75). Domyślnie wyłączone.

## 3. Dock (`Dock.qml`)

- Okno docka: `implicitHeight: vertical ? 0 : 62 + 76` = **138** (Dock.qml:29; analogicznie szerokość pionowo 138, Dock.qml:28) — okno większe niż sam dock (miejsca na wysunięcie/hover), nie sam pasek.
- Grubość ciała docka: `thick = Theme.taskbar ? 54 : 62` (Dock.qml:260). Pozycja wzdłużna/kross wg `dockLevel`:
  level 2 (wysunięty) = `floatGap (5)`, level 1 (wyjrzał) = `-(thick-26)`, schowany = `-(thick-6)` (Dock.qml:261–263);
  animacja `acrossPos`: spring **3.4 / damping 0.3 / epsilon 0.3** (Dock.qml:275); `alongPos`: 300 ms easeDecel (Dock.qml:264).
- Szerokość (poziomo): `dockRow.implicitWidth + 28` (padding 14 z każdej strony); warianty `dockWide`/taskbar odejmują marginesy od szerokości okna (Dock.qml:265–266).
- Rogi ciała: `radius: Theme.radius (18)`; przy taskbarze rogi stykające się z paskiem = `innerRadius (6)` (Dock.qml:269–273).
- Kafelek aplikacji: **46×46** (Dock.qml:120–141); w trybie label: `46 + 8 + min(96, labelText) + 6` (Dock.qml:120).
  Skala: przeciąganie **1.18**, wciśnięcie **0.86**, hover (tryb mac): `1 + 0.75*hoverGain²` (Dock.qml:145–150);
  `lift`: hover -7 px, maclift -16*gain (Dock.qml:150). Springi: pozycja **6/0.3/eps 0.2** (Dock.qml:153–154),
  skala **spring 9/damping 0.5** (mac) lub **5/0.26** (reszta), epsilon 0.002 (Dock.qml:157); kolor 120 ms ColorAnimation (Dock.qml:158).
- Wskaźnik uruchomienia: kreska/punkt pod kafelem — poziomo **9×4** (zminimalizowane: 5×5 kropka), radius `height/2`,
  kolor accent (zminimalizowane: subtext), animacja szerokości 150 ms (Dock.qml:172–176). Pionowo lustrzanie.
- Przycisk Start (Dock.qml:233–242): poziomo **36×46** (pionowo 46×36), ikona 40×40 w środku ramki;
  skala hover **1.15**, press **0.82**, spring **5/0.26/eps 0.002** (Dock.qml:241–242).
- Separator paragrafu: pionowa linia 2×28 r1 (Dock.qml:331–337), odstęp między kafelkami `spacing: 8` (Dock.qml:302).
- Dodatkowo: `pressAndHoldInterval: 380` (Dock.qml:186) — przytrzymanie = menu kontekstowe (kontekstowe akcje jak w Glitter).

## 4. Start menu (`StartMenu.qml`) + Search (`Search.qml`)

StartMenu to popup biblioteki kategorii (tryb `grid`, Theme.qml:161 `startStyle: "grid"`), nie jeden prosty panel:
- Strona kategorii: `width: 4*156 + 3*22` = **690**, `height: 3*192 + 2*14` = **604** (StartMenu.qml:68–69);
  delegat kategorii **156×192** (StartMenu.qml:111–112); wnętrze, ikona kategorii **156×156 r34** (StartMenu.qml:144–146),
  siatka ikon **58×58**, ikona **27×27** (StartMenu.qml:170–188, spacing 4).
- Lista (drugi styl / panel boczny): szerokość **380**, wysokość `min(parent.height-120, 600)`, radius **32** (StartMenu.qml:259–263),
  margines wewnętrzny 12, wiersz **52** (sekcja otwarta r20 / zamknięta r26; wiersz aplikacji r18) (StartMenu.qml:272–307).
  Cień: spread 18, offsetY 8 (StartMenu.qml:323).
- Tryb pełnoekranowy (`grid`): `implicitWidth 640, implicitHeight 480` (StartMenu.qml:337–338), panel radius **36** (StartMenu.qml:354),
  margines 26, górny margines 70, komórka siatki wysokość **112** (StartMenu.qml:372–384); cień spread 22, offsetY 10 (StartMenu.qml:419).
- Pager kategorii: kropki **22×9 aktywna / 9×9 nieaktywna, r4.5** (StartMenu.qml:238–240).
- Wejście: `slideY: UI.startView ? 0 : 110` (StartMenu.qml:55) — panel wjeżdża o 110 px, kaskada przez `Rise`.

Search (wyszukiwarka globalna, `Search.qml`):
- Przycisk krawędziowy: tryb nie-paskowy **54×54 r18** (Search.qml:42–44), tryb paskowy **380×46 r23** (Search.qml:42–44: `edgeWin.bar ? 380 x 46 : 54x54`).
- Strefa hot: pas **12 px** (Search.qml:34–35) lub po najechaniu 96/90 px (`edgeHover.hovered ? 96 : 12` poziomo, `90 : 12` w trybie bar).
- Wyniki: animacja otwarcia interpoluje szerokość/wysokość od przycisku do panelu (`startW/startH → pw/58`, Search.qml:307–308),
  promień `min(height/2, 20 + (1-prog)*8)` (Search.qml:311), cień spread 16 offsetY 7 (Search.qml:314);
  wiersz: miniatura **38×38** (r19 kolor / r13 reszta, Search.qml:410–411).
- Wiersze mają kaskadę `Rise` (patrz §6), otwierane po `MouseArea` / klawiaturze; lista wyników clipping wg postępu (Search.qml:365–377).

## 5. Control Center / popupy (`Popups.qml`, `QsTile.qml`, `SmallTile.qml`, `Slide.qml`, `WaveSlide.qml`)

- Panel CC: szerokość **392** (Popups.qml:1043), wysokość = zawartość strony + 32.
  Siatka kafelków: `gap 8, rowH 66, cellW = (width - gap*3)/4` (4 kolumny) (Popups.qml:363–365);
  wysokość siatki = `rows*rowH + (rows-1)*gap` (Popups.qml:416).
- Kafelek duży (`QsTile`): ikona **58** wysokości komórki pionowej (Popups.qml:581–582), główny promień **26** (Popups.qml:593);
  przycisk usuwania/rotacji **26×26 r13** (Popups.qml:653–669), wcięcie klikalności `-4` (Popups.qml:659).
  Drag-resize liczy komórki wg `cellW/rowH+gap` (Popups.qml:715–716).
- Pływający popup: szerokość **380** + zawartość (Popups.qml:752, 926/927, 938/939); kalendarz: wysokość = zawartość + 32, radius **28**, cień pool (Popups.qml:763–766);
  clipboard: lista max wysokość **460** (Popups.qml:959).
- Tray popup: szerokość `max(150, trayRow.implicitWidth + 32)` (Popups.qml:1485), zawartość max wysokość 440, margines 10 (Popups.qml:1552–1561).
- Media/CC-duży odtwarzacz: `tall >= 190` (Popups.qml:273), okładka `cs = tall ? 80 : 46` (Popups.qml:274), radius `tall ? 24 : 16` (Popups.qml:290);
  tytuł 17 px (tall) / 15 px, artysta 12 px subtext (Popups.qml:305–306).
- Przyciski media: mały **46×38 r18→9 po wciśnięciu** (Popups.qml:79–101, animacja radius 140 ms easeDecel);
  główny **76×58 r22→14**, poboczne **58×52 / 46×46** (Popups.qml:180–217); w małym odtwarzaczu **76/56 × 36, r16/18→10** (Popups.qml:319–332).
  Wszystkie zmiany radiusu: 140 ms, easeDecel (wzorzec „mniej zaokrąglony po wciśnięciu”).
- Suwaki: `Slide.qml` / `WaveSlide.qml` (osobne pliki; dokładne tory/uchwyty — TODO-Next-Step: przeczytać Slide.qml/WaveSlide.qml co do linii przed przepisywaniem suwaków; w Popups tor główny ma wysokość 58/36 wg kontekstu powyżej).

## 6. Animacja wejścia listy — kaskada (`Rise.qml`)

Pełny plik 32 linie: `SequentialAnimation { Pause(min(index,8)*36 ms); Parallel { opacity 0→1 240 ms easeDecel; scale 0.94→1 360 ms OutBack } }` (Rise.qml:15–22).
Opóźnienie rośnie z indeksem (cap 8 → max 288 ms), elementy pojawiają się góra→dół / lewo→prawo wg kolejności listy.
`replay()` zeruje opacity i odtwarza; wywoływane przy `active=true` i `Component.onCompleted` (Rise.qml:24–31).
To jest wzorzec kaskad w Start/Szukaj/ustawieniach/plikach — w Rust odpowiada temu osobny „entrance delay”
per element (nie jeden globalny fade panelu).

## 7. Rogi ekranu, powiadomienia (`Corner.qml`, `CornerMask.qml`, `Toast.qml`)

- Rogi: każde okno **22×22** (Corner.qml:18–19, CornerMask.qml:13–14), czarne (`#000000`), warstwa Overlay, `mask: Region{}` (niełapiące myszy),
  `exclusionMode: Ignore`, widoczne tylko gdy `!Theme.sharp` (Corner.qml:20–24). Kształt: łuk o promieniu = szerokość okna (22).
- Toast/powiadomienie: okno 420 szer. (Toast.qml:25), karta **400 szer., min. wysokość 80, radius 26** (Toast.qml:35–38),
  cień spread 18 offsetY 8 (Toast.qml:48), ikona **46×46 r23** (Toast.qml:54–56), treść max 2 linie tytułu / `notifLines` (domyślnie 4) treści (Toast.qml:90–101).
- Centrum powiadomień: w Popups — historia do `notifMax (8)` na liście; kalendarz j.w.

## 8. Gesty / zachowanie (skrót, nie liczby)

- Bar: autohide tylko w trybie taskbar (z dockiem); pulpity klikalne i scrollowane (wsRow w Bar.qml, kropki §2);
  elementy paska mają feedback Seg (press scale + hover/press tint).
- Dock: chowanie gdy okno zasłania (`dockAutoHide`), hot-zone przy krawędzi, przeciąganie kafelków (dragDx), press-and-hold 380 ms = menu.
- Start: wybór stylu grid/list, pozycja ikony start/end, pager kategorii.
- Search: hot-zone krawędzi 12 px, rozwijanie po najechaniu, klawiatura + mysz, ESC zamyka.
- CC: edytowalna siatka (drag, resize, usuwanie, rotacja kafelka), strony (main/list), zasilanie z potwierdzeniem (armed).
- PIN/hasło: `PassShapes.qml` (losowe kształty zamiast kropek) — dokładne kształty/animacje TODO-Next-Step (przeczytać PassShapes.qml i lock w glitter-login).
- Muzyka: karta z okładką/tytułem, wizualizer 4 kreski w pasku, lyrics — dokładne TODO (MusicLink/MusicProgress + glitter-music).
- Rotation Surface / tablet: `Tablet.qml`, `RotateButton.qml` istnieją — dokładne progi/animacje TODO (zweryfikować na Surface).

## 9. Hyprland / dekoracje okien — TODO-Next-Step

W paczce jest `yumi/hypr/hyprland.lua` + skrypty (`bars.sh`, `barhide.sh`, `decor-poll.sh`, `rotate.sh`, `snap.sh`, itd.).
W tym kroku NIE przepisano ich co do linii — następny krok: przeczytać hyprland.lua (animacje okien, blur, cienie wył. domyślnie `frameShadow:false`,
rogi okien, gesty, autostart) i sprzątnąć do §9. Wiadomo z Theme: cienie ramek domyślnie **wyłączone** (frameShadow, Theme.qml:124),
a pasek tytułowy (`Decor.qml`/`DecorBody.qml`) ma własną animację kurczenia — liczby do dopisania po przeczytaniu.

## 10. Tabela najważniejszych stałych (do Rust)

```
Theme.floatGap      = 5
Theme.radius        = 18        (zewnętrzne rogi kapsuł/docka)
Theme.innerRadius   = 6         (rogi na styku segmentów)
Theme.barH          = 38        (taskbar: 54)
Theme.barSpace      = 48        (= barH + 2*floatGap; exclusiveZone)
Bar window height   = 83        (= floatGap + barH + 40)
Seg press           = spring 6/0.3/0.002; scale x 0.955 / y 0.92; tint hover 0.07 press 0.18
Seg shadow          = spread 10 offsetY 4 strength 0.7
Seg enter           = opacity 260ms easeDecel; scale 0.82->1 380ms OutBack(1.3)
Dock thick          = 62        (taskbar: 54)
Dock body padding   = 28 szer.  (14/stronę); radius 18 (taskbar-styk 6)
Dock tile           = 46x46; gap 8; label max 96
Dock indicator      = 9x4 r2 accent (minimized: 5x5 subtext)
Dock springs        = across 3.4/0.3/0.3; tile pos 6/0.3/0.2; scale 5/0.26 (mac: 9/0.5)
StartBtn            = 36x46 (poziom); hover 1.15 press 0.82 spring 5/0.26
Start (grid page)   = 690x604; karta kategorii 156x192; ikona kat. 156 r34; ikona 58/27
Start (lista)       = 380 szer.; radius 32; wiersz 52
Start (fullscreen)  = 640x480; radius 36; komórka h112
Search button       = 54x54 r18 (bar: 380x46 r23); hot zone 12px
CC panel            = 392 szer.; grid gap 8 rowH 66 (4 kol.)
CC popups           = 380 szer.; calendar r28; clipboard maxH 460
Corner              = 22x22 (czarne, overlay, bez maski)
Toast               = 400 szer. minH 80 r26; shadow 18/8
Rise cascade        = delay min(idx,8)*36ms; opacity 240ms easeDecel; scale 0.94->1 360ms OutBack
Durations           = fast 120 / base 240 / slow 400 ms
Glass               = alpha 0.55 (min 0.45); blur passes 2
Palette0 Mocha      = base #1e1e2e mantle #181825 crust #11111b accent #cba6f7
```

## 11. Rozbieżności Leafy (Rust) vs QML103 — grep-check

Policzone `grep` (słowo dokładne `grep -w` w QML desktop; w Rust `grep -rn`):
`38: QML 33 / Rust (38.0) 5`, `62: 13 / 2`, `392: 1 / 2`, `380: 16 / 2`.
Leafy ma już: bar thickness 38 (`config.rs:510`), dock thickness 62 (`config.rs:532`), glass 0.55,
segmented pill z mniejszym radiusem na styku (shell.rs) — to jest zgodne kierunkowo.
Najważniejsze rozbieżności do poprawy w następnym kroku (przepisanie stałych):

1. **Dock tile = wyliczany, nie 46.** Leafy: `tile = rect.h * 0.70` (shell.rs paint_dock) → przy h=62 daje ~43.4,
   gap = `tile*0.22` (~9.5) zamiast stałych **46 / gap 8**. Ikony to litery (`first_letter`), nie ikony z desktop-entry.
2. **Start = brak paneli z §4.** Leafy nie ma grid 690×604 / listy 380 r32 / fullscreen 640×480 jako osobnych layoutów
   kategorii (jest prosty launcher z search_h 48 / row_h 40). Karty kategorii, pager kropek 22×9, slideY 110 — do dodania.
3. **CC = brak siatki 392 / gap8 / rowH66.** W Rust nie ma edytowalnej siatki 4-kolumnowej CC jak Popups.qml:363–365,1043;
   brak dużych kafelków z usuwaniem/rotacją/resize i stron zasilania 1:1.
4. **Rogi ekranu 22×22 — brak w Leafy.** Corner.qml/CornerMask.qml (overlay, mask pusta) nie mają odpowiednika Rust;
   Leafy ma tylko zaokrąglenie paneli (`radius*1.6` w shell.rs:786), nie czarne rogi fizycznego ekranu.
5. **Springi/sekwencje Glitter ≠ M3 tokens.** Leafy używa tokenów M3 Expressive (380/0.8 itd.);
   QML używa Qt SpringAnimation z konkretnymi parami (Seg 6/0.3, dock across 3.4/0.3, tile 5/0.26 lub 9/0.5, StartBtn 5/0.26)
   oraz krzywych easeDecel/easeAccel/easeStd i czasów 120/240/400. Do odwzorowania w `spring.rs` jako osobne tokeny Glitter,
   nie podmianą M3 w ciemno.
6. (Dodatkowo) **Kaskada Rise** — Leafy ma własny entrance, nie `min(idx,8)*36ms + opacity 240 easeDecel + scale 0.94→1 360 OutBack` per wiersz.
7. (Dodatkowo) **Seg press scale/tint** — Leafy nie ma dokładnego feedbacku Seg: skala x0.955/y0.92, tint accent 0.07/0.18, shadow segmentu 10/4/0.7.

## 12. Mapowanie 1:1 → pliki Rust (następny krok, nie ten)

- `leafy-core/src/config.rs` — stałe Theme: floatGap 5, radius 18, innerRadius 6, barH 38/54, dock thick 62, corner 22.
- `leafy-core/src/spring.rs` — tokeny Glitter: (6,0.3), (3.4,0.3), (5,0.26), (9,0.5) + krzywe easeDecel/Accel/Std + czasy 120/240/400.
- `leafy-shell/src/shell.rs` — paint Bar/Seg (feedback, shadow), Dock (tile 46/gap8/indicator/StartBtn 36×46), rogi 22, kaskada Rise.
- `leafy-shell/src/widgets.rs` / nowe moduły — Start (grid/list/fullscreen), CC (siatka 392), Search (54×54, hot-zone 12), toasty 400 r26.
- `leafy-render/src/software.rs` — glass alpha max(0.45,0.55)=0.55 bez rim/mirror/highlight; cienie segmentów.
- Testy: snapshoty stałych layoutu, hit-test Seg/Dock, tokeny springów (wartości z §10), kaskada Rise (delay cap 8).

## 13. Pliki do przeczytania w następnym kroku (kolejność)

1. `Slide.qml`, `WaveSlide.qml`, `PassShapes.qml`, `Tablet.qml`, `RotateButton.qml` (suwaki/PIN/tablet/rotacja co do linii).
2. `hypr/hyprland.lua` + `Decor*.qml` (paski tytułowe okien, blur, animacje, autostart).
3. `glitter-music` (shell.qml + składowe) — lyrics/wizualizer 1:1.
4. Ustawienia aplikacji (`glitter-settings/shell.qml`) — które klucze Theme są edytowalne w UI (mapowanie na leafy-settings).
5. `glitter-login/greeter/shell.qml` — ekran logowania (kształty PIN, animacja unoszenia logo).
