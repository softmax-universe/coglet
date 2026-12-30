#!/bin/zsh
# encode.sh framesdir NN-name : H.264 loop under 1.5 MB plus poster from frame 0
cd ${0:A:h:h}; for q in 17 19 21 23 25 27 29; do
ffmpeg -loglevel error -y -framerate 24 -i $1/%04d.png -c:v libx264 -preset slow -crf $q -pix_fmt yuv420p -colorspace bt709 -color_primaries bt709 -color_trc bt709 -vf "scale=out_color_matrix=bt709" -movflags +faststart -an out/$2.mp4
s=$(stat -f %z out/$2.mp4); [ $s -lt 1450000 ] && break; done
cp $1/0000.png out/$2.png; echo "$2 crf=$q bytes=$s"
