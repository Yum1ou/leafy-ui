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

# Widżet, który dodatek rysuje sam (opis niżej).
[widget.NAZWA]
label = "Podpis"
icon = heart
size = 2x2               # kolumny x wiersze; potem można go rozciągać
run = "./rysuj.sh"       # wypisuje kształty
every = 30               # co ile sekund uruchomić znowu
tap = "polecenie"        # dotknięcie poza miejscami `tap`
live = false             # true: program działa cały czas i sam się odświeża
card = true              # false: bez karty pod spodem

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
- Widżety działają tylko wtedy, gdy widać pulpit.
- Dodatek nie rysuje własnych okien ani nie podmienia kodu powłoki. Do
  sterowania z zewnątrz jest `leafyctl`.

## Rysowanie widżetu

Program (w dowolnym języku) wypisuje kształty, po jednym w linii. Rozmiar pola
dostaje w `LEAFY_W` i `LEAFY_H`, punkt (0, 0) to lewy górny róg.

```
color primary            kolor następnych kształtów; `primary/40` = 40% krycia,
                         `#rrggbb` = własny. Nazwy: primary, secondary, tertiary,
                         ich on_…, …_container i on_…_container, card, text,
                         muted, error. Zmieniają się razem z motywem
rect X Y W H [PROMIEŃ]
circle X Y PROMIEŃ
line X1 Y1 X2 Y2 GRUBOŚĆ
ring X Y PROMIEŃ GRUBOŚĆ OD DO    łuk; 0 = góra, 1 = cały obrót
text X Y ROZMIAR left|center|right TEKST     (bold = grubszy)
icon X Y ROZMIAR NAZWA            środek ikony
image X Y W H PROMIEŃ PLIK        PNG albo JPEG, ścieżka od folderu dodatku
tap X Y W H POLECENIE             miejsce do dotknięcia
```

Przy `live = true` program działa bez przerwy: po każdym obrazku wypisuje
`show` (do 60 na sekundę; trzeba opróżnić bufor, w Pythonie `flush=True`), a na
wejściu dostaje linie `tap X Y` i `size W H`. Po `size` powinien sam odpowiedzieć
linią `size W H` i rysować w nowym rozmiarze; bez tego obraz jest skalowany. Gdy
widżetu nie widać, program staje na najbliższym `show`, a po zdjęciu z pulpitu
kończy się (SIGTERM).

```python
#!/usr/bin/env python3
# Piłka, która odbija się i ucieka po dotknięciu.
import os, random, select, sys, time
w, h = float(os.environ["LEAFY_W"]), float(os.environ["LEAFY_H"])
x, y, dx, dy = w / 2, h / 2, 90, 60
while True:
    if select.select([sys.stdin], [], [], 0)[0]:
        said = sys.stdin.readline().split()
        if not said:
            break
        if said[0] == "tap":
            dx, dy = random.uniform(-200, 200), random.uniform(-200, 200)
    x, y = x + dx / 30, y + dy / 30
    if not 14 < x < w - 14: dx, x = -dx, min(max(x, 14), w - 14)
    if not 14 < y < h - 14: dy, y = -dy, min(max(y, 14), h - 14)
    print(f"color primary\ncircle {x} {y} 14\nshow", flush=True)
    time.sleep(1 / 30)
```

Kod: `leafy-shell/src/drawn.rs` (rysowanie widżetów), `leafy-core/src/addons.rs` (czytanie, włączanie), `leafy-shell/src/addons.rs`
(odpowiedzi poleceń), wbudowane: `assets/addons/`.
