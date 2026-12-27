# Dodatki

Dodatek to folder z plikiem `addon.conf` w `~/.local/share/leafyui/addons/NAZWA/`
(nazwa: litery bez ogonków, cyfry, `-`, `_`). Format jak w `leafy.conf`. Włącza
się go w Ustawienia → Dodatki; tam też „Zrób własny z przykładu”. Po zmianie
pliku wyłącz i włącz dodatek. Folder nazwany jak wbudowany dodatek zastępuje go.

**Dodatek uruchamia polecenia z uprawnieniami użytkownika.** Nic nie jest
włączone samo z siebie.

```ini
[addon]
name = "Nazwa"
about = "Jedno zdanie"

# Element paska. Da się go też położyć jako widżet na pulpicie.
[bar.NAZWA]
label = "Podpis"
icon = memory            # lista: ICONS w crates/leafy-shell/src/addons.rs
run = "polecenie"        # pierwsza linia (do 60 znaków) to pokazywany tekst
every = 10               # co ile sekund
tap = "leafy-app files"  # co robi dotknięcie
place = end              # start | center | end: gdzie trafia po włączeniu

# Kafelek w Centrum sterowania (do 16 naraz).
[tile.NAZWA]
label = "Podpis"
icon = microphone
tap = "polecenie"
state = "polecenie"      # kod 0 = włączony; bez tego kafelek tylko coś uruchamia

# Dowolne ustawienie z leafy.conf: [set.SEKCJA]. `%addon%` w tekście = folder
# dodatku (tapeta, kursor…). `[set.bar.*]` = wszystkie paski i dock.
[set.decor]
border = 0
[set.bar.*]
accent_border = true
```

- Poprzednie wartości leżą w `[addons]` w `leafy.conf` i wracają po wyłączeniu;
  to, co zmieniono ręcznie w międzyczasie, zostaje.
- Polecenia idą przez `sh` w folderze dodatku, najwyżej 10 s, i tylko wtedy,
  gdy element jest na ekranie (kafelki: gdy Centrum sterowania jest otwarte).
- Dodatek nie rysuje własnych okien ani nie podmienia kodu powłoki. Do
  sterowania z zewnątrz jest `leafyctl`.

Kod: `leafy-core/src/addons.rs` (czytanie, włączanie), `leafy-shell/src/addons.rs`
(odpowiedzi poleceń), wbudowane: `assets/addons/`.
