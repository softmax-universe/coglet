#!/bin/zsh
# contact sheet: sheet.sh out.png cols size files...
o=$1; c=$2; z=$3; shift 3; a=(); f=""; l=""; i=0
for x in $@; do a+=(-i $x); f+="[$i]scale=${z}:${z}[v${i}];"; l+="$((i%c*z))_$((i/c*z))|"; i=$((i+1)); done
for j in $(seq 0 $((i-1))); do f+="[v${j}]"; done
ffmpeg -loglevel error -y $a -filter_complex "${f}xstack=inputs=${i}:layout=${l%|}:fill=white" -frames:v 1 $o
