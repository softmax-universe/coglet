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

The four `app-icons` references come from Actions run
[51155329939](https://github.com/softmax-universe/coglet/actions/runs/51155329939),
source commit `296c440d33738e2cab5b22987fdacbbfff2f7d94`. That run matched all 129
other references.
