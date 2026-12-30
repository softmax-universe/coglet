#!/bin/zsh
# liveclips.sh: every bear x scheme x behaviour from the live renderer, into out/live/NN/scheme/name.mp4. Resumable.
R=${0:A:h:h}; B=${BEARSHOT:-$R/live/.build/release/bearshot}
for g in "7 2 4 6 9" "1 3 5 8 10"; do (for n in ${=g}; do nice $B clips --bear $n --size 320 --out $R/out/live --assets $R/live/Assets; done) & done; wait; echo LIVE CLIPS DONE
