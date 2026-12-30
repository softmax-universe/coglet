#!/bin/zsh
# verify.sh NN sheetdir : check specs of a finished mp4 and lay out frames from every beat, plus a 120 px thinking frame
cd ${0:A:h:h}; f=(out/$1-*.mp4); f=${f[1]}; mkdir -p $2
ffprobe -v error -select_streams v -show_entries stream=codec_name,pix_fmt,width,height,r_frame_rate,nb_frames,duration:format=size -of csv=p=0 $f | tr '\n' ' '; echo $f
ffmpeg -loglevel error -y -i $f -vf "select='eq(n,11)+eq(n,20)+eq(n,34)+eq(n,52)+eq(n,66)+eq(n,82)+eq(n,94)+eq(n,101)+eq(n,112)+eq(n,126)+eq(n,142)+eq(n,158)+eq(n,170)+eq(n,178)+eq(n,188)+eq(n,199)+eq(n,211)+eq(n,217)+eq(n,223)+eq(n,234)',scale=320:320,tile=5x4" -frames:v 1 -fps_mode vfr $2/$1.png
