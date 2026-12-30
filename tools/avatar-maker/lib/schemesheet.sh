#!/bin/zsh
# schemesheet.sh workdir : 10 bears (across) x every scheme (down), into out/schemes/contact-sheet.jpg
cd ${0:A:h:h}; w=$1; mkdir -p $w; S=(original tuxedo panda cocoa blossom mint midnight sunshine)
for n in 01 02 03 04 05 06 07 08 09 10; do for s in $S; do echo "$s $n"; done; done | xargs -P 3 -L1 zsh -c '[ -f '$w'/$0/$1_0000.png ] || lib/schemetest.sh '$w' $0 $1 0 360'
f=(); for s in $S; do for n in 01 02 03 04 05 06 07 08 09 10; do f+=($w/$s/${n}_0000.png); done; done
lib/sheet.sh $w/sheet.png 10 240 $f; ffmpeg -v error -y -i $w/sheet.png -q:v 2 out/schemes/contact-sheet.jpg; echo SHEET DONE
