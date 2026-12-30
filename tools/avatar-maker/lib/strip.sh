#!/bin/zsh
# strip.sh dir num : every still of one bear, four across
${0:A:h}/sheet.sh $1/strip$2.png 4 400 $1/$2_*.png
