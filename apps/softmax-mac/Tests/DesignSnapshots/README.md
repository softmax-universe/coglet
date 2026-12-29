# Reviewed native design references

## Welcome copy refresh (visual review pending)

The 18 Welcome and voice-page references changed by the Babybear/shortcut wording
fix are copied byte-for-byte from the native design artifact in Actions run
[52569570503](https://github.com/softmax-universe/coglet/actions/runs/52569570503),
source commit `cbce3a5881c8c1f1d9d02f3e89657f74c2c94905`, artifact
[18170860364](https://github.com/softmax-universe/coglet/actions/runs/52569570503/artifacts/18170860364).
The archive SHA-256 is `5c650a64a541073a81541e22cb6adac615db1a823d0f30ab5927029592d9660e`.
Only the 18 onboarding PNGs reported as different by that run were replaced;
the other 117 references are unchanged. Changed pixels are confined to the
Welcome description and voice/permission copy areas; all captures remain 620×600.
The unchanged comparator passes all 135 artifact captures against these references.
Its missing-coverage and raster-mutation tests also pass. No tolerance or coverage
was relaxed. This artifact comparison is not a fresh native render or visual
approval: independent visual review of the linked native comparisons and a new
Mac CI comparison remain required. No images were synthesized or recolored.

## Earlier reference provenance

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

The two `settings-plugins` references show the **Accounts** and **On this Mac** groups,
including both Find files and Windows. They are copied byte-for-byte, not synthesized or
spliced, from `DesignSnapshots/{light,dark}-settings-plugins.png` in the
`Softmax-native-design-and-comparisons` artifact `18198689957` from Actions run
[52644285488](https://github.com/softmax-universe/coglet/actions/runs/52644285488),
source commit `ca78aa85471db3a849455b35ce34b35b302873ee`.
That run matched all 133 other references. Its strict comparison correctly failed against
the previous Windows-only references; it was not full qualification.

An independent image-capable coordinator review opened both fresh captures and found no
clipping or overlap in the Find files title, subtitle, icon, toggle or spacing in either
appearance. See the [review and scope limits](https://github.com/softmax-universe/coglet/pull/1958#issuecomment-8205884535).
Nonblocking observations include centered wrapped sidebar labels, Spotify URI wrapping, and
toggle states distinguished mainly by knob position. Content below the capture boundary,
other sizes, focused-window behavior, runtime behavior and quantitative contrast were not
verified by that static review. It is not merge approval. The strict comparator remains
unchanged; latest-head native CI must compare fresh captures against these references.
