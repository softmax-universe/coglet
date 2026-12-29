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

The two `settings-plugins` references show the **Accounts** and **On this Mac** groups with one
<<<<<<< 5e4fd8ef464daa044974a4b3223f0005860e6411
row per plugin, followed by the Screen Sharing computers. They are copied byte-for-byte from the
native design artifact in Actions run
[52591542625](https://github.com/softmax-universe/coglet/actions/runs/52591542625),
source commit `c8355c9717c82de983874783b38538de1fde701d`, artifact `18177328915`.
That run matched every other reference. Against the previous captures, the **Find files** row is
new and moves the content below it down, and the **Volume and quitting apps** description has its
current text. These two captures were checked only by text recognition and pixel inspection and
still require independent visual review; copying native output and passing the pixel comparator
alone are not visual approval.
=======
row per plugin, including Windows, followed by the Screen Sharing computers. They are copied
byte-for-byte from the native design artifact in Actions run
[52588859353](https://github.com/softmax-universe/coglet/actions/runs/52588859353),
source commit `1238cdb93c4bb900629e5680aafc950e351b3dc1`, artifact `18178068561`.
That run matched all 133 other references and passed UI smoke. Against the previous references,
text recognition identifies the Windows row and updated volume/battery/disk summary. Pixel
inspection establishes identical sidebars and content above y=911; the lower content from
(200,980) to (745,1645) is byte-identical after a 75px downward shift for the new row.
The scrolling page consequently shows less of its bottom in the fixed-height capture.
These captures were inspected programmatically, not opened visually in this worker; independent
visual review remains required. Copying native output and passing the comparator alone are not
visual approval.
>>>>>>> 64dd4af94536931b02e90bc4210c1d2a308de697
