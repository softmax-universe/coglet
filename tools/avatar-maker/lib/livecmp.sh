#!/bin/zsh
# livecmp.sh NN out.png "name@frame ..." [size]: Blender's clip frames on top, the same live frames underneath (needs .tmp/clip frames)
R=${0:A:h:h}; n=$1; o=$2; S=${4:-480}; A=(); B=(); D=$R/.tmp/live/cmp$n
for q in ${=3}; do
  x=${q%@*}; f=${q#*@}
  $R/live/.build/release/bearshot frames --bear $((10#$n)) --behavior $x --out $D --size $S --bg ${BG:-f3d795} --at $(( f/24.0 )) || exit 1
  A+=($D/$n-$x/$(printf %04d $f).png); B+=($R/.tmp/clip/$n-$x/$(printf %04d $f).png)
done
$R/lib/sheet.sh $o $#A $S $B $A
