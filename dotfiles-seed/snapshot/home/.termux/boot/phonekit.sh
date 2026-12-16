#!/data/data/com.termux/files/usr/bin/sh
termux-wake-lock 2>/dev/null
runsvdir /data/data/com.termux/files/usr/var/service >/dev/null 2>&1 &
