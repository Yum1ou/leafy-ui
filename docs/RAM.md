# Pamięć LeafyUI

Pomiar: `/proc/PID/smaps` (PSS = pamięć dzielona rozliczona na procesy,
„prywatna” = Private_Dirty). Nested w Hyprlandzie, wyjście 1320×1680 przy
skali 2, build `--profile fast`, 23.12.2026.

| Proces | Przed | Po (leniwe czcionki, `mem::lean`) |
|---|---|---|
| kompozytor + powłoka | PSS 142 MiB, prywatna 79 | PSS 109, prywatna 47 |
| `leafy-app files` | PSS 53, prywatna 43 | PSS 28, prywatna 18 |
| `leafy-app music` | PSS 52, prywatna 43 | PSS 20, prywatna 11 |
| `leafy-app settings` | PSS 54, prywatna 44 | PSS 21, prywatna 11 |
| `playerctl`, `pactl`, `udevadm` | po 0–2 | bez zmian |

Razem z trzema otwartymi oknami: ~180 MiB PSS (przedtem ~300).

## Porównanie z innymi środowiskami (27.12.2026)
Tabela w README: ile środowisko dokłada do gołego systemu, czyli
`MemTotal - MemAvailable` z sesją minus to samo bez niej.
- LeafyUI: maszyna QEMU (CachyOS, 4 vCPU, 2,6 GB RAM, 1368×912, obraz liczony
  przez procesor), ok. 4 minuty po starcie, bez okien: 524,4 MiB z sesją, 361,6
  MiB po jej zamknięciu, różnica 162,9. Jeden rozruch, trzy odczyty.
  Sam `leafyui`: 134 MiB PSS; reszta to PipeWire i usługi sesji.
- Pozostałe: ComputingForGeeks (październik 2026), Ubuntu 26.04 w Proxmoxie,
  2 vCPU, 4 GB RAM, 1280×800, mediana 9 odczytów; goły system 427 MiB.
- To różne dystrybucje i zestawy usług (Ubuntu instaluje pełne „flavours”),
  więc porównanie jest orientacyjne.

## Co zjadało pamięć
- **Czcionki**: fontdue przy wczytaniu zamienia każdy glif na geometrię:
  ~1 MB na krój Google Sans, ~8 MB na każdą z trzech grubości Phosphor,
  ~9 MB czcionka mono z systemu. Każdy proces trzymał wszystkie (~36 MB),
  choć rysuje jedną grubość ikon. Teraz krój parsuje się przy pierwszym
  użyciu (`TextEngine` → `Face::font`, `OnceLock`), wbudowane pliki nie są
  kopiowane (`load_font_static`).
- **Areny malloc**: każdy wątek (Wayland, D-Bus, czytniki `playerctl`/`pactl`,
  okładki, biblioteka) mógł dostać własną arenę. `leafy_core::mem::lean()`:
  najwyżej 2 areny, zwrot wolnego szczytu sterty od 1 MiB; `mem::trim()` po
  tapecie i skanie biblioteki.

## Zostało (kompozytor)
- Kopii tapety w RAM już nie ma: zdjęcie jest tylko teksturą (`load_wallpaper`
  w `main.rs`), a mała rozmyta kopia powstaje tylko dla szkła na CPU.
  Zmierzone w nested z oknem ustawień: PSS 96 → 90 MiB.
- Biblioteki GL (libgallium ~30 MB, LLVM ~19 MB) są dzielone i liczą się do
  PSS tylko częściowo; bez nich nie ma GPU.
- Sterownik GL i bufory SHM klientów (memfd ~18 MB przy kilku oknach).

## Jak zmierzyć
```sh
for P in $(pgrep -x leafyui) $(pgrep -x leafy-app); do
  awk '/^Pss:/{p+=$2} /^Private_Dirty:/{d+=$2} END{print p/1024, d/1024}' /proc/$P/smaps
done
```
