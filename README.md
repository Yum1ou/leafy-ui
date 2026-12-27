 **LeafyUI**

What if a desktop environment was both pretty and lightweight? More than Material 3 Expressive design, built in Rust

[![LeafyUI trailer](docs/media/trailer.webp)](docs/media/trailer.mp4)

*Click it to watch the whole trailer, with music*

##
 **Design**

Material 3 Expressive with buttery-smooth spring animations and powerful customization. One wallpaper colours everything, even your browser and the websites in it

| | |
|---|---|
| ![Windows](docs/media/desktop.webp) | ![Picture editor](docs/media/editor.webp) |
| ![Sheets](docs/media/sheets.webp) | ![Console mode](docs/media/console.webp) |

##
 **Performance**

Lazy-loading and strict memory budgets

##
 **Apps**

Files, music, photos, notes, a clock and a store come with it, and so do a picture editor, a recorder, a small office (documents, spreadsheets, slides, PDFs, vector drawings) and a sandbox for programs you don't trust. Film editing, making music, drawing and a few games are one click away in the store

##
 **Installation**

The installer builds locally and should work on most distros, regardless of your init and whether it's glibc or musl
```sh
# System-wide install (sudo)
git clone https://github.com/Yum1ou/leafy-ui.git || git -C leafy-ui pull
sh leafy-ui/install.sh
```
```sh
# User-only install (~/.local)
git clone https://github.com/Yum1ou/leafy-ui.git || git -C leafy-ui pull
sh leafy-ui/install.sh --user
```
The same commands update it later

Want the login screen to match? Settings → Login & privacy → Install Leafy Login. It has the same wallpaper and colours, widgets you can place anywhere, a PIN pad and a choice of desktop. The switch next to it brings your previous login screen back

LibreWolf is installed along with it, already in your colours. Rather have another browser? Add `--no-browser`, Firefox and Chromium get the same treatment

##
 **Credits**

* **Yumiou**: For the vision and ideas that make the perfect desktop environment, defining what every pixel should look like and how it should behave, planning optimizations, and testing every update and prototype
* **takyon303**: For helping with development, and for Phosphor icons

This project would not have been possible in this timeframe without the help of AI coding assistants:
* **Claude Opus 5.6**: For improving everything and features that are very hard to do for other models
* **DeepSeek 4.1 Flash**: For rewriting the project from scratch in Rust
* **Claude Sonnet 5.5 (Free)**: For the initial Quickshell prototypes, which laid a solid foundation
* **Glyph Cluster**: For being free and not having usage limits

And thank you to everyone whose work you can see here:
* **GNOME and KDE artists**: For the wallpapers (CC BY-SA, [names and links](assets/wallpapers/CREDITS.md))
* **Phosphor**: For the icons (MIT)
* **Google and AOSP**: For Material Symbols and the Android icons (Apache 2.0), and for Google Sans (OFL)
* **Unicode CLDR**: For the names of the emoji, in English and Polish ([Unicode License](https://www.unicode.org/license.txt))
* **Smithay**: For the Rust library that makes writing a Wayland compositor possible (MIT)
* **Broke For Free**: For ["Night Owl"](https://archive.org/details/Directionless_EP-8295), the music in the trailer ([CC BY 3.0](https://creativecommons.org/licenses/by/3.0/), shortened and slightly sped up)

LeafyUI itself is under the [MIT licence](LICENSE), so do whatever you like with it
