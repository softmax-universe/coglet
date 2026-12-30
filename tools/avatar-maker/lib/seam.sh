#!/bin/zsh
# seam.sh NN : average pixel change across the loop point against the loop's own normal frame steps
cd ${0:A:h:h}; f=(out/$1-*.mp4); ffmpeg -loglevel error -stream_loop 1 -i ${f[1]} -vf "scale=160:160,tblend=all_mode=difference,signalstats,metadata=print:key=lavfi.signalstats.YAVG:file=-" -frames:v 260 -f null - | awk -F= -v n=$1 '/YAVG/{a[++i]=$2} END{m=0;for(j=1;j<=239;j++){s+=a[j];if(a[j]>m){m=a[j];k=j}} printf "%s seam=%.3f mean=%.3f max=%.3f@%.2fs\n",n,a[240],s/239,m,k/24}'
