#!/bin/zsh
# clips.sh NN jobs names... : full 360 px clips to out/clips/NN/name.mp4 plus a poster. Finished clips and frames are kept, so it resumes.
cd ${0:A:h:h}; n=$1; J=$2; shift 2; mkdir -p out/clips/$n .tmp/clip; L=()
for x in $@; do [ -f out/clips/$n/$x.mp4 ] || L+=($x); done
for j in $(seq 1 $J); do g=(); for ((i=j;i<=$#L;i+=J)); do g+=($L[i]); done; [ $#g -gt 0 ] && (blender -b --factory-startup -P lib/behave.py -- $n ${(j:,:)g} --out .tmp/clip --size 360 --samples 24 2>&1 | grep --line-buffered -A9 'Traceback\|Error:\|DONE' | grep --line-buffered -v Saved | while read a b c; do
  if [ "$a" = DONE ]; then d=.tmp/clip/$n-$b; ffmpeg -nostdin -loglevel error -y -framerate 24 -i $d/%04d.png -c:v libx264 -preset slow -crf 20 -pix_fmt yuv420p -colorspace bt709 -color_primaries bt709 -color_trc bt709 -vf "scale=out_color_matrix=bt709" -movflags +faststart -an out/clips/$n/$b.mp4; k=$(printf %04d $(( $(ls $d | wc -l) * 2 / 5 ))); ffmpeg -nostdin -loglevel error -y -i $d/$k.png -q:v 4 out/clips/$n/$b.jpg; echo "$n $b $c"; else echo "$a $b $c"; fi; done) & done; wait; echo "$n CLIPS $(ls out/clips/$n/*.mp4 | wc -l)"
