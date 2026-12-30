#!/bin/zsh
# behcheck.sh NN outdir stills names... : check stills of behaviours, then contact sheets (one row per behaviour, 10 rows a sheet) as outdir/NN-sheetK.jpg
cd ${0:A:h:h}; n=$1; o=$2; k=$3; shift 3; L=($@); J=3; for j in 1 2 3; do g=(); for ((i=j;i<=$#L;i+=J)); do g+=($L[i]); done; [ $#g -gt 0 ] && (blender -b --factory-startup -P lib/behave.py -- $n ${(j:,:)g} --stills $k --out $o --size 240 --samples 16 2>&1 | grep -A9 'Traceback\|Error:' ) & done; wait
s=1; while [ $#L -gt 0 ]; do r=(${L[1,10]}); L=(${L[11,-1]}); f=(); for x in $r; do q=($o/$n-$x/*.png); f+=(${q[1,$k]}); done; lib/sheet.sh $o/$n-sheet$s.png $((k*2)) 200 $f; s=$((s+1)); done
