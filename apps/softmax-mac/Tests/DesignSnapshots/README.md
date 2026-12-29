# Reviewed native design references

The 312 non-menu PNGs were captured by the native SwiftUI design matrix in GitHub
Actions run [49120701556](https://github.com/softmax-universe/coglet/actions/runs/49120701556),
source commit `c057e693307808051410035fb68de8ab4b7b115f`.
They are copied from the `Softmax-native-design-and-comparisons` artifact, not
synthesized, recolored, or rendered from browser mockups.

The palette refresh uses neutral light/dark surfaces and indigo/purple brand
accents. Existing Face artwork and semantic error red remain unchanged.
All 368 native states were visually reviewed across light, dark, increased
contrast, and standard/large text. The 64 settings references were reviewed again
after increasing the sidebar section-count caption to body size, including a
full-size dark increased-contrast large-text General view. Long settings pages
retain their existing scrolling behavior. No new clipping or palette defects
were found in the reviewed captures.

That source run passed native build/unit tests, Release archive, and UI smoke
(including the unchanged accessibility audit). Its snapshot comparison failed
against the old forest-green references, as expected. The refreshed references
for the 312 retained non-menu states are byte-identical to that run. During
conflict resolution onto main, the 56 menu references were retained from PR
#713's native AppKit status-menu implementation rather than restoring the
superseded SwiftUI menu renders. The strict comparator and accessibility gates
are unchanged; subsequent CI must compare a fresh native capture against all
368 reviewed references.

The two `settings-plugins` references come from Actions run
[52442074106](https://github.com/softmax-universe/coglet/actions/runs/52442074106),
source commit `eb88552b51e0ec9175c3be276255d975bfda8969`, artifact
`Softmax-native-design-and-comparisons` (ID `18116095603`). They are byte-for-byte
native captures of the scaled help text and stacked computer editor update.
The artifact matched the other 133 references. Both images retain their 760 × 1720
canvas; changed pixels are confined to the detail content at x=210…730,
y=1279…1708. This is raster/provenance verification, not a claim of visual review;
independent visual inspection and a fresh native comparison remain required.

The two `app-icons` references, with the computer icon in front, come from Actions run
[51235788048](https://github.com/softmax-universe/coglet/actions/runs/51235788048),
source commit `81d080863d71047b33ac31c9d7c6cb164956335f`. That run matched all 131
other references.

The two `app-icons-expanded` references, with text bubbles for the app in front, come from
Actions run [51257303679](https://github.com/softmax-universe/coglet/actions/runs/51257303679),
source commit `40e36b3a37c76204f6b6cffb47189e7729a57bce`. That run matched all 131 other
references.

The 24 menu and command list references with **Show Babybear** in place of "Summon Cogent"
come from Actions run
[51327761690](https://github.com/softmax-universe/coglet/actions/runs/51327761690),
source commit `dce368a69a9fe41b06fcad59607da7d3c96f061f`. Each old and new pair was compared
side by side, and only that title and the menu width it sets changed. That run matched every
other reference.

The two `settings-plugins` references, with the **Clipboard** plugin row and the **System** row's
app quitting summary, come from Actions run
[52447979881](https://github.com/softmax-universe/coglet/actions/runs/52447979881),
source commit `136195602d1d7dfd336fa5cb53b566a5168e8ab4`. Against the references on `main`, the
list is the same, moved down by the Clipboard row's height below that row. That run matched every
other reference.
