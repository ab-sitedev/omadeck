#!/bin/bash
# omadeck live source: is Omarchy's night light on?
#
# Prints {"state":"on"} while hyprsunset's temperature is below 6000 K (the test Omarchy's
# toggle and bar use) and {"state":"off"} otherwise, including while hyprsunset isn't
# running: once at start, again on every change, and whenever omadeckd sends a line on stdin
# (it does after the key's action has run, to see what actually happened).
#
# hyprsunset has no change events, so this looks every SECONDS (default 1): one
# `hyprctl hyprsunset temperature`, about 4 ms.
#
#   [key.source]
#   type = "command"
#   command = "live/nightlight-watch.sh"    # or "live/nightlight-watch.sh 2"
#
# See docs/design/state-keys.md.

poll=${1:-1}
identity=6000 # omarchy-toggle-nightlight's IDENTITY_TEMP

state() {
  local out
  # A failed query prints an error with numbers in it (the socket's path), so only a clean
  # answer that's a whole number counts.
  if out=$(hyprctl hyprsunset temperature 2>/dev/null) &&
    [[ $out =~ ^[[:space:]]*([0-9]+)[[:space:]]*$ ]] && ((BASH_REMATCH[1] < identity)); then
    echo on
  else
    echo off
  fi
}

last= asked=yes
while :; do
  s=$(state)
  if [[ -n $asked || $s != "$last" ]]; then
    printf '{"state":"%s"}\n' "$s"
    last=$s
  fi
  asked=
  if IFS= read -r -t "$poll" _; then
    asked=yes
  elif (($? <= 128)); then
    # Not a timeout but the end of stdin (an older omadeckd gives /dev/null): sleep instead.
    sleep "$poll"
  fi
done
