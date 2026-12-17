# Invoked with sh -c. The destination is $0, the launcher is $1 and the action is $2.
set -eu
dir=${0%/*}
if [ -L "$0" ] || [ -e "$0" ]; then
    if [ "$2" != remove ] || [ ! -f "$0" ] || [ -L "$0" ] || ! printf %s "$1" | /usr/bin/cmp -s - "$0"; then
        echo "Another file already exists at $0. Facet left it unchanged." >&2
        exit 1
    fi
elif [ "$2" = remove ]; then
    exit 0
fi

if [ ! -w "$dir" ]; then
    [ "$(/usr/bin/id -u)" = 0 ] || exit 77
    /bin/mkdir -p "$dir"
fi
if [ "$2" = remove ]; then
    exec /bin/rm "$0"
fi

# Publish the complete executable without overwriting an existing command.
tmp=$(/usr/bin/mktemp -d "$dir/.facet.XXXXXXXX")
trap '/bin/rm -f "$tmp/facet"; /bin/rmdir "$tmp"' EXIT
printf %s "$1" > "$tmp/facet"
/bin/chmod 755 "$tmp/facet"
/bin/ln -h "$tmp/facet" "$0"
