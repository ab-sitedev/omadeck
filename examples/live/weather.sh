#!/bin/sh
# weather.sh: an omadeck live key showing the temperature and a weather glyph, from wttr.in.
#
# Copy it to ~/.config/omadeck/live/ and give a key this source:
#
#   [key.source]
#   type = "command"
#   command = "live/weather.sh London"   # run in ~/.config/omadeck; no city = wttr.in guesses
#   interval_ms = 900000                 # every 15 minutes
#
# It prints one line, e.g. {"text":"12°C","glyph":"f0597","caption":"London"}, and exits.
# With no network it prints nothing and exits 1, so the key keeps its last face.
# WEATHER_UNITS=u gives °F (the default, m, gives °C).
set -u

city=${1:-}
units=${WEATHER_UNITS:-m}
place=$(printf '%s' "$city" | sed 's/ /+/g')

# %t is the temperature (+12°C), %x the sky as plain symbols (o, m, mm, //, *, …).
out=$(curl -fsS --max-time 10 "https://wttr.in/$place?format=%t|%x&$units") || exit 1
case $out in
  *'|'*) ;;
  *) exit 1 ;;
esac
temp=${out%%|*}
temp=${temp#+}
sky=${out#*|}

case $sky in
  o) glyph=f0599 ;;                       # sunny
  m) glyph=f0595 ;;                       # partly cloudy
  mm | mmm) glyph=f0590 ;;                # cloudy
  =) glyph=f0591 ;;                       # fog
  / | . | //) glyph=f0597 ;;              # rain, showers
  ///) glyph=f0596 ;;                     # heavy rain
  x | x/) glyph=f067f ;;                  # sleet
  '*' | '*/' | '**' | '*/*') glyph=f0598 ;; # snow
  '!/' | '/!/' | '*!*') glyph=f067e ;;    # thunder
  *) glyph=f0590 ;;
esac

json() { printf '%s' "$1" | sed 's/\\/\\\\/g; s/"/\\"/g'; }

if [ -n "$city" ]; then
  printf '{"text":"%s","glyph":"%s","caption":"%s"}\n' "$(json "$temp")" "$glyph" "$(json "$city")"
else
  printf '{"text":"%s","glyph":"%s"}\n' "$(json "$temp")" "$glyph"
fi
