#!/bin/zsh
# nine.sh out.png "NN ..." [size]: idle in Blender (top, .tmp/nine) against live (below), each on the bear's own backdrop colour
R=${0:A:h:h}; o=$1; S=${3:-400}; A=(); B=()
for n in ${=2}; do bg=$(python3 -c "
import glob,struct,json;d=open(glob.glob('$R/live/Assets/$n-*.bear')[0],'rb').read();print(json.loads(d[16:16+struct.unpack('<I',d[4:8])[0]])['palette']['bg'][1:])")
  $R/live/.build/release/bearshot frames --bear $((10#$n)) --behavior idle --at 1.25 --bg $bg --out $R/.tmp/live/nine & A+=($R/.tmp/nine/$n-idle/0030.png); B+=($R/.tmp/live/nine/$n-idle/0030.png); done; wait
$R/lib/sheet.sh $o $#A $S $A $B
