#!/bin/bash
# Uses PetalStat on a Mac as a person would, with real clicks and keys, and takes pictures of the screen.
#   mac.sh <PetalStat.app> <folder for the pictures>
# For GitHub's Macs: it starts and ends PetalStat, and switches its start at login on and off again.
set -u
app=$1 pictures=$2
settings="$HOME/Library/Application Support/PetalStat"
agent=$HOME/Library/LaunchAgents/io.github.insidetheflux.petalstat.plist
title_bar=28 failed=0
[[ $(sw_vers -productVersion) == 2[6-9].* ]] && title_bar=32

fail() { echo "::error::$*"; failed=1; }
shot() { screencapture -x "$pictures/$1.png" && echo "    picture: $1"; }
events() { osascript -e "tell application \"System Events\" to $1" 2>&1; }
key() { events "key code $1" > /dev/null; sleep 0.4; }      # 36 Return, 53 Esc, 125 arrow down

# Waits up to 25 seconds for something to become true, and says whether it did.
expect() {
  local text=$1 n
  shift
  for ((n = 0; n < 25; n++)); do
    if "$@"; then echo "  ok: $text"; return 0; fi
    sleep 1
  done
  fail "$text"
  windows
  return 1
}
not() { ! "$@"; }
running() { [[ $(pgrep -x petalstat | wc -l) -eq $1 ]]; }
in_dock() { events 'get name of every UI element of list 1 of process "Dock"' | grep -q PetalStat; }

# JavaScript with the functions of the window system; prints what it returns, or the error.
js() { osascript -l JavaScript -e "ObjC.import('CoreGraphics'); $1" 2>&1; }

# PetalStat's windows on the screen, one on each line: layer x y width height title.
# Layer 0 is an ordinary window, 3 one that stays on top.
windows() {
  js "
    const own = '$(pgrep -x petalstat | tr '\n' ' ')'.split(' ').filter(Boolean).map(Number);
    ObjC.deepUnwrap(ObjC.castRefToObject(\$.CGWindowListCopyWindowInfo(\$.kCGWindowListOptionOnScreenOnly, 0)))
      .filter(w => own.includes(w.kCGWindowOwnerPID))
      .map(w => [w.kCGWindowLayer, w.kCGWindowBounds.X, w.kCGWindowBounds.Y, w.kCGWindowBounds.Width,
                 w.kCGWindowBounds.Height, w.kCGWindowName].join(' '))
      .join('\n')"
}
has() { windows | grep -q " $1\$"; }                       # a window with this title
on_layer() { windows | grep -q "^$1 .* PetalStat\$"; }
menu_open() { windows | grep -q '^101 '; }                 # the layer of menus
in_front() { events 'get name of first process whose frontmost is true'; }

# Real mouse events: pairs of an event type and a place, with a pause after each.
mouse() {
  js "
    const [moved, down, up, dragged] = [5, 1, 2, 6];
    for (const [type, x, y] of $1) {
      \$.CGEventPost(\$.kCGHIDEventTap, \$.CGEventCreateMouseEvent(\$(), type, { x: x, y: y }, 0));
      delay(0.08);
    }
    ''" | grep .
  sleep 0.5
}
click() { mouse "[[moved, $1, $2], [down, $1, $2], [up, $1, $2]]"; }
drag() {
  local steps='' i
  for i in 1 2 3 4 5 6 7 8 9 10; do steps+=", [dragged, $(($1 + ($3 - $1) * i / 10)), $(($2 + ($4 - $2) * i / 10))]"; done
  mouse "[[moved, $1, $2], [down, $1, $2]$steps, [up, $3, $4]]"
}
scroll() { js "\$.CGEventPost(\$.kCGHIDEventTap, \$.CGEventCreateScrollWheelEvent2(\$(), 1, 1, $1, 0, 0)); ''" | grep .; sleep 1; }

# A click in the window, so far from its right edge and from the top of what PetalStat draws (src/host/menu.rs).
in_window() {
  local x y width
  read -r _ x y width _ < <(windows | grep ' PetalStat$') && click $((x + width - $1)) $((y + title_bar + $2))
}
menu_button() { in_window 62 31; }
row() { in_window 160 $((64 + 38 * $1 + 19)); }

# The icon in the menu bar: a click opens its menu, and the arrow keys and Return choose a line of it.
click_icon() {
  local x y
  IFS=', ' read -r x y < <(events "get position of menu bar item 1 of menu bar 2 of (first process whose unix id is $pid)")
  click $((x + 20)) $((y + 12))
  sleep 1
}
choose() {
  local n
  click_icon
  menu_open || echo "    the menu is not open; in front: $(in_front)"
  for ((n = 0; n < $1; n++)); do key 125; done
  key 36
}
SHOW=1 OVERLAY=2 PREFERENCES=4 MINIMIZE=5 QUIT=6

sw_vers -productVersion; uname -m; sysctl -n machdep.cpu.brand_string
codesign --verify --deep --strict "$app" || fail "the signature is broken"
[[ $(lipo -archs "$app/Contents/MacOS/petalstat") == "x86_64 arm64" ]] || fail "not for both processors"

echo "== a double click on the app"
open "$app"
expect "the window opens" has PetalStat
pid=$(pgrep -n -x petalstat)
expect "the app is in the Dock" in_dock
sleep 6
shot 1-window
windows

echo "== keys"
key 45      # N
expect "N changes the theme" grep -q "lotus" "$settings/settings.properties"
sleep 3
shot 2-key-n

echo "== the menu in the window"
menu_button; sleep 1
shot 3-menu
row 5; sleep 1                       # Preferences...
row 1
expect "start at login is on" test -e "$agent" && plutil -p "$agent"
shot 4-preferences
row 1
expect "start at login is off" test ! -e "$agent"
row 2
expect "always on top is on" on_layer 3
row 2
expect "always on top is off" on_layer 0
key 53; sleep 2
expect "Esc closes only the menu" running 1

echo "== the icon in the menu bar"
click_icon
shot 5-menu-bar-menu
key 53
choose $MINIMIZE
expect "Minimize to tray hides the window" not has PetalStat
expect "and takes the app out of the Dock" not in_dock
shot 6-only-in-the-menu-bar
open "$app"
expect "a double click on the app brings the window back" has PetalStat
expect "and the app into the Dock" in_dock
expect "without a second copy" running 1
echo "    in front: $(in_front); load:$(uptime | sed 's/.*averages*://')"
choose $MINIMIZE
expect "hidden again" not has PetalStat
choose $SHOW
expect "Show PetalStat brings it back" has PetalStat
choose $OVERLAY
expect "Show Overlay opens the overlay" has 'PetalStat Overlay'
expect "and hides the window" not has PetalStat
sleep 3
shot 7-overlay-from-the-menu
choose $SHOW
expect "Show PetalStat brings the window back" has PetalStat
expect "and closes the overlay" running 1
"$app/Contents/MacOS/petalstat" &
sleep 4
expect "a second copy leaves at once" running 1
choose $PREFERENCES
sleep 2
shot 8-preferences-from-the-menu

echo "== a double click, and then the menu of the icon"
for pause in 0 0 1 3 6 0; do
  choose $MINIMIZE
  expect "hidden" not has PetalStat
  echo "  -- the menu $pause s after the window is back; load:$(uptime | sed 's/.*averages*://')"
  open "$app"
  expect "back" has PetalStat
  sleep "$pause"
  click_icon
  for n in 1 2 3 4; do
    echo "    menu open: $(menu_open && echo yes || echo no), in front: $(in_front)"
    sleep 0.5
  done
  shot "11-menu-after-$pause"
  key 53
done
choose $QUIT
expect "Quit ends it" running 0

echo "== the overlay by itself"
open "$app" --args --overlay
expect "the overlay opens" has 'PetalStat Overlay'
expect "and is not in the Dock" not in_dock
sleep 4
read -r layer x y width _ < <(windows | grep Overlay)
echo "  layer $layer, $width wide, at $x,$y"
drag $((x + width / 2)) $((y + width / 2)) $((x + width / 2 - 600)) $((y + width / 2 + 300))
moved() { local a b; read -r _ a b _ < <(windows | grep Overlay) && ((a < x - 500 && b > y + 200)); }
expect "it can be dragged" moved
read -r _ x y width _ < <(windows | grep Overlay)
scroll 3
bigger() { local w; read -r _ _ _ w _ < <(windows | grep Overlay) && ((w > width)); }
expect "the wheel makes it bigger" bigger
windows
shot 9-overlay
cat "$settings/overlay.properties"
read -r _ x y width _ < <(windows | grep Overlay)
click $((x + width / 2)) $((y + width / 2))
key 53
expect "Esc closes it after a click on it" running 0

echo "== what PetalStat says about its start, and a screenshot of its own"
CPU_BLOOM_TIMING=1 CPU_BLOOM_AUTO_SCREENSHOT=6 CPU_BLOOM_PICTURES=$pictures CPU_BLOOM_EXIT_AFTER=12 \
  "$app/Contents/MacOS/petalstat" --theme=plumeria || fail "it ended with $?"

ls "$settings"
for report in "$HOME"/Library/Logs/DiagnosticReports/petalstat*; do
  if [[ -e $report ]]; then fail "crash report: $report"; head -c 4000 "$report"; fi
done
exit "$failed"
