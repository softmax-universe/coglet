#!/bin/zsh
# stills.sh outdir times size nums... : renders check stills, three bears at a time
o=$1; t=$2; z=$3; shift 3
printf '%s\n' $@ | xargs -P 3 -n 1 ${0:A:h}/one.sh $o $t $z
