#!/bin/sh
[ "$1" = -db-path ] || exit 1
database=$2
shift 2
[ "$1" = -preview-width ] && shift 2
[ -e "$database.hook" ] && . "$database.hook"
case $1 in
    list) tac "$database" | sed 's/\t.*/\t…/' ;;
    decode)
        line=$(grep "^$2	" "$database") || exit 1
        printf %s "${line#*	}" | base64 -d
        ;;
esac
