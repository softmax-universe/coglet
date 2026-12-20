#!/bin/bash
args=()
for a in "$@"; do
  case "$a" in
    -m64|-fuse-ld=*|-B*|-Wl,--as-needed|-nodefaultlibs|-pie|-no-pie|-static-pie) ;;
    -lgcc|-lgcc_eh) args+=(-lgcc_s) ;;
    -Wl,*) IFS=, read -ra p <<< "${a#-Wl,}"; args+=("${p[@]}") ;;
    *) args+=("$a") ;;
  esac
done
echo "CCARGS: ${args[*]}" >> /tmp/cc.log
exec $CC_LD --library-path $CC_LP $CC_LLD -flavor gnu -dynamic-linker $CC_LD $CC_LIBS $CC_PRE "${args[@]}" -lc $CC_POST
