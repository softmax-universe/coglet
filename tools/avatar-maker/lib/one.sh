#!/bin/zsh
# one.sh outdir times size num
cd ${0:A:h:h}; timeout 100 blender -b --factory-startup -P lib/make.py -- $4 --stills $2 --size $3 --samples 24 --out $1 2>&1 | grep -A6 'Traceback\|Error' | sed "s/^/$4: /"
