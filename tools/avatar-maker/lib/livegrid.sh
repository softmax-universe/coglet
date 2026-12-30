#!/bin/zsh
# livegrid.sh out.png size: ten bears x all schemes, live
R=${0:A:h:h}; o=$1; S=${2:-180}; B=$R/live/.build/release/bearshot; C=(${(f)"$($B list | awk '$1=="scheme"{print $2}')"}); D=$R/.tmp/live/grid
for n in {1..10}; do $B frames --bear $n --scheme ${(j:,:)C} --behavior happy --at 0.2 --size $S --bg dfe2e6 --out $D || exit 1; done
F=(); for s in $C; do x="-$s"; [ $s = original ] && x=""; for n in {01..10}; do F+=($D/$n-happy$x/0005.png); done; done; $R/lib/sheet.sh $o 10 $S $F
