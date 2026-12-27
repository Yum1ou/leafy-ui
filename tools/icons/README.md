# Icon fonts

`crates/leafy-shell/assets/fonts/`:

- `MaterialSymbolsRounded.ttf`, `MaterialSymbolsRounded-Fill.ttf`: Google
  Material Symbols Rounded (Apache-2.0), static instances `opsz 24, wght 500,
  GRAD 0`, FILL 0 and 1, subset to the icons the shell uses. Fetched from the
  Google Fonts CSS API (no browser User-Agent gives TTF):

  ```
  https://fonts.googleapis.com/css2?family=Material+Symbols+Rounded:opsz,wght,FILL,GRAD@24,500,<FILL>,0&icon_names=<sorted,comma,list>
  ```

  The names in the subset (aliases included) are in `material-names.txt`. To
  add an icon: add its name, download both files again with every name of the
  list (sorted, comma separated), and add the codepoint to `iconfont::material`
  or `iconfont::mat`. Use the canonical codepoint and check it is in both
  files (the outline and the filled font map some aliases differently).

  Then run `python merge.py` on both files (fontTools, skia-pathops): the
  filled instances have overlapping contours whose seams show as dashes.

- `LeafyAndroid.ttf`: the Android 17 status bar Wi-Fi from AOSP
  `frameworks/base/packages/SettingsLib/res/drawable/ic_wifi_3.xml`, branch
  `android17-release` (Apache-2.0): outer arc, inner arc and dot, one glyph
  each on a shared 16.21×12 grid (U+E000..U+E002); unlit parts are drawn at
  45 % alpha as in `ic_wifi_0..2`. And SystemUI's auto-rotate tile of the same branch
  (`vd_autorotate.xml`), on (U+E003) and off (U+E004), and its battery saver (`path_battery_saver_on`), U+E005, and
  its Wi-Fi that is off (`ic_signal_wifi_off.xml`), U+E006. Rebuild with
  fontTools and skia-pathops from this
  directory: `python build_android.py ../../crates/leafy-shell/assets/fonts/LeafyAndroid.ttf`.

The battery is not a font: `iconfont::android_battery` draws AOSP
android17 `BatteryFrame` (a 24×13 body, radius 4, and a 1.5×6 cap one unit
after it) with rounded rectangles.
