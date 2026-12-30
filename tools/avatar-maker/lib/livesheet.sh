#!/bin/zsh
# livesheet.sh NN scheme outprefix [size]: every behaviour live, two moments each, 100 pictures to a sheet
R=${0:A:h:h}; n=$1; s=$2; o=$3; S=${4:-200}; D=$R/.tmp/live/all$n-$s; L=($(cat $R/.tmp/names)); sx=""; [ $s = original ] || sx="-$s"
$R/live/.build/release/bearshot frames --bear $((10#$n)) --scheme $s --behavior ${(j:,:)L} --out $D --size $S --at 0.7,1.9 --bg ${BG:-e9e4dc} || exit 1
F=(); for x in $L; do F+=($D/$n-$x$sx/0017.png $D/$n-$x$sx/0046.png); done
for k in 1 2; do $R/lib/sheet.sh $o$k.png 12 $S ${F[$(( (k-1)*96+1 )),$(( k*96 ))]} & done; wait
