#!/bin/zsh
# ten.sh dir frameA frameB : two sheets (a.png, b.png) with five bears across, two frames down
S=${0:A:h}/sheet.sh; d=$1
$S $d/a.png 5 400 $d/{01,02,03,04,05}_$2.png $d/{01,02,03,04,05}_$3.png & $S $d/b.png 5 400 $d/{06,07,08,09,10}_$2.png $d/{06,07,08,09,10}_$3.png; wait
