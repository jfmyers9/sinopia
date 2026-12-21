#!/bin/sh
set -eu
exec python3 -B -m unittest discover -s "$1" -p "$2" -v
