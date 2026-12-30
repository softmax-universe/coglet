#!/bin/zsh
# schemetest.sh outdir scheme "nums" [times] [size] : check stills of a scheme
cd ${0:A:h:h}; mkdir -p $1; for n in ${=3}; do blender -b --factory-startup -P lib/make.py -- $n --stills ${4:-0} --size ${5:-400} --samples 32 --scheme $2 --out $1/$2 2>&1 | grep -A6 'Traceback\|Error'; done
