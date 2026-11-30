#!/bin/bash
# omadeck: the Mute key's action, to pair with live/mute-watch.sh.
#
# mute-watch.sh shows "muted" if the sink Omarchy's volume keys control
# (`omarchy-audio-output-sink`) or the default sink is muted. Omarchy's own mute toggle only
# touches the first, so a muted default sink (muted from pavucontrol, say) could never be
# unmuted from the key. So: if either is muted, unmute both; otherwise mute the way Omarchy
# does (`omarchy-audio-output-volume mute-toggle`, OSD and all).
#
#   [key.action]
#   type = "script"
#   path = "live/mute-toggle.sh"
#
# See docs/design/state-keys.md.

export LC_ALL=C # pactl translates "yes" and "no"

sinks=()
controlled=$(omarchy-audio-output-sink 2>/dev/null)
default=$(pactl get-default-sink 2>/dev/null)
[[ -n $controlled ]] && sinks+=("$controlled")
[[ -n $default && $default != "$controlled" ]] && sinks+=("$default")

muted=
for s in "${sinks[@]}"; do
  [[ $(pactl get-sink-mute "$s" 2>/dev/null) == *yes ]] && muted=yes
done

if [[ -z $muted ]]; then
  exec omarchy-audio-output-volume mute-toggle
fi

for s in "${sinks[@]}"; do
  pactl set-sink-mute "$s" 0
done

# The OSD Omarchy shows on unmute: the controlled sink's volume.
percent=$(pactl get-sink-volume "${sinks[0]}" 2>/dev/null |
  awk 'NR == 1 { for (i = 1; i <= NF; i++) if ($i ~ /%$/) { sub("%", "", $i); print $i; exit } }')
omarchy-osd -i volume-high -p "${percent:-0}" 2>/dev/null || true
