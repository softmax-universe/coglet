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
row per plugin, including Windows, followed by the Screen Sharing computers. They are copied
byte-for-byte from the native design artifact in Actions run
[52588859353](https://github.com/softmax-universe/coglet/actions/runs/52588859353),
source commit `1238cdb93c4bb900629e5680aafc950e351b3dc1`, artifact `18178068561`.
That run matched all 133 other references and passed UI smoke. Against the previous references,
text recognition identifies the Windows row and updated volume/battery/disk summary. Pixel
inspection establishes identical sidebars and content above y=911; the lower content from
(200,980) to (745,1645) is byte-identical after a 75px downward shift for the new row.
The scrolling page consequently shows less of its bottom in the fixed-height capture.
The preparing worker inspected these captures programmatically; that was not visual approval.
A subsequent [independent visual inspection](https://github.com/softmax-universe/coglet/pull/1942#issuecomment-8200143300)
reviewed both appearances alongside the previous references and difference images. It found the
Windows row, icon, text, off toggle, spacing, contrast and displaced lower content visually
acceptable, with no layout, clipping or rendering defects. The inspection identifies the exact
reference bytes by SHA-256:

- Light: `24c63c89def40c8e39964b7e0e8d408716973496e5d9d8e4bbd583452c31bc01`
- Dark: `b14799239e15b0e92e8b27a9c1a96d9930c0c7cf018f458ef6e264806357a11e`

That inspection covers these two reference images only, not merge approval or qualification of
later source changes. Copying native output and passing the comparator alone are not visual
approval.
