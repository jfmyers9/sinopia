#!/bin/sh
# Run in /mnt/us/extensions/sinopia. KMC starts this after the scriptlet is selected.
set -eu
case "${1:-}" in check|read) ;; *) exit 2 ;; esac
mkdir .running || { echo "Sinopia is already running or the launch lock remains."; exit 1; }
restore=no
child=
cleanup() {
    result=$?
    trap - EXIT
    trap '' HUP INT TERM
    set +e
    if [ -n "$child" ]; then
        kill -TERM "$child" 2>/dev/null
        wait "$child" 2>/dev/null
    fi
    if [ "$restore" = yes ]; then
        case "$(status lab126_gui)" in
            *start/running*) ;;
            *) start lab126_gui || { echo "Kindle UI restart failed"; result=1; } ;;
        esac
    fi
    rmdir .running
    echo "Sinopia exit $result"
    exit "$result"
}
trap cleanup EXIT
trap 'exit 129' HUP
trap 'exit 130' INT
trap 'exit 143' TERM
exec >last-run.txt 2>&1
fbink="$(pwd)/../../koreader/fbink"
[ -x "$fbink" ] || { echo "Missing koreader/fbink"; exit 1; }
[ -d books ] && [ -d state ] && [ -w state ] || { echo "Check books and state folders"; exit 1; }
for tool in status stop start lipc-set-prop lipc-wait-event; do
    command -v "$tool" >/dev/null || { echo "Missing $tool"; exit 1; }
done
case "$(status lab126_gui)" in
    *start/running*) ;;
    *) echo "Kindle UI is not running. Close other readers first."; exit 1 ;;
esac
./kindle_device --check-pw5 "$fbink"
echo "PW5 check passed"
[ "$1" = read ] || exit 0

# Teardown can send HUP or TERM to the launcher. Arm recovery *before* requesting
# the stop, including when Upstart changes state but reports a failure.
trap '' HUP TERM
restore=yes
stop lab126_gui
case "$(status lab126_gui)" in
    *stop/waiting*) ;;
    *) echo "Kindle UI did not stop"; exit 1 ;;
esac
sleep 2
trap 'exit 129' HUP
trap 'exit 143' TERM
./kindle_device --run-pw5 "$fbink" &
child=$!
result=0
wait "$child" || result=$?
child=
exit "$result"
