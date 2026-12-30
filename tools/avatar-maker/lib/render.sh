#!/bin/zsh
# render.sh framesroot NN : full 240-frame loop, blend file, mp4 and poster. Resumes if interrupted.
cd ${0:A:h:h}; n=$2; f=(bears/b${n}_*.py); name=${${f[1]:t:r}#b??_}; mkdir -p $1/$n
blender -b --factory-startup -P lib/make.py -- $n --loop $1/$n --size 640 --samples 48 --save > $1/$n.log 2>&1
[ $(ls $1/$n | wc -l) -eq 240 ] && lib/encode.sh $1/$n $n-$name || echo "$n INCOMPLETE"
