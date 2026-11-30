#!/bin/bash
# omadeck live source: is the sound output (or, with `input`, the microphone) muted?
#
# Prints {"state":"on"} while muted and {"state":"off"} while not: once at start, again on
# every change, and whenever omadeckd sends a line on stdin (it does after the key's action
# has run, to see what actually happened). {"state":"unknown"} when it can't tell (no
# PipeWire/PulseAudio, no device), which draws the key as configured.
#
#   output (default): the sink Omarchy's volume keys control. `omarchy-audio-output-sink`
#                     follows a DSP sink (speaker tuning, EasyEffects) down to the physical
#                     one; it counts as muted if that sink or the default sink is muted.
#   input:            the default microphone, which `omarchy-audio-input-mute` toggles.
#
# Event-driven: `pactl subscribe` reports every change, so nothing is polled.
#
#   [key.source]
#   type = "command"
#   command = "live/mute-watch.sh"          # or "live/mute-watch.sh input"
#
# See docs/design/state-keys.md.

export LC_ALL=C # pactl translates "yes" and "no"

case ${1:-output} in
  output) what=sink ;;
  input) what=source ;;
  *)
    echo "usage: mute-watch.sh [output|input]" >&2
    exit 2
    ;;
esac

targets=()
resolve() {
  if [[ $what == source ]]; then
    targets=(@DEFAULT_SOURCE@)
    return
  fi
  local default controlled
  default=$(pactl get-default-sink 2>/dev/null)
  controlled=$(omarchy-audio-output-sink 2>/dev/null)
  targets=()
  [[ -n $controlled ]] && targets+=("$controlled")
  [[ -n $default && $default != "$controlled" ]] && targets+=("$default")
}

state() {
  local t out seen=unknown
  for t in "${targets[@]}"; do
    out=$(pactl "get-$what-mute" "$t" 2>/dev/null) || continue
    case $out in
      *yes) echo on && return ;;
      *no) seen=off ;;
    esac
  done
  echo "$seen"
}

last=
# Print the state if it changed, or always with "always".
report() {
  local s
  s=$(state)
  if [[ $1 == always || $s != "$last" ]]; then
    printf '{"state":"%s"}\n' "$s"
    last=$s
  fi
}

resolve
report always

# One stream of lines: omadeckd's requests (as "request") and pactl's events. The requests
# come in on fd 3, since a background job's own stdin is /dev/null.
exec 3<&0
{
  while IFS= read -r _ <&3; do echo request; done &
  pactl subscribe
  kill $! 2>/dev/null
} | while IFS= read -r line; do
  case $line in
    request) resolve; report always ;;
    # The default device changed, or one came or went.
    *"on server"* | *"'new' on $what #"* | *"'remove' on $what #"*) resolve; report ;;
    *" on $what #"*) report ;;
  esac
done
echo "pactl subscribe ended" >&2
exit 1
