#!/usr/bin/env bash
# Installs PetalStat from this folder, by default into ~/.local: for you alone, and without root.
#   ./install.sh                             install, or update what is installed
#   ./install.sh --sensors                   the same, and the menu entry starts petalstat-sensors
#   ./install.sh --uninstall                 remove it again; your settings stay
#   sudo ./install.sh --prefix=/usr/local    for every account on this computer (also with --uninstall)
#
# Under the prefix it writes these and nothing else:
#   bin/petalstat, bin/petalstat-sensors
#   share/petalstat/                         the frames of Lotus and Plumeria, and the licences
#   share/applications/petalstat.desktop
#   share/icons/hicolor/*/apps/petalstat.png
# If "Start at login" is on for another copy, it is changed to start the installed one.
set -euo pipefail
umask 022

fail() { echo "install.sh: $*" >&2; exit 1; }

prefix=${HOME:+$HOME/.local}
start=petalstat
uninstall=
for argument in "$@"; do
  case $argument in
    --prefix=*) prefix=${argument#--prefix=} ;;
    --sensors) start=petalstat-sensors ;;
    --uninstall) uninstall=1 ;;
    -h | --help) sed -n '2,/^set /{/^set /d; s/^# \{0,1\}//; p;}' "$0"; exit 0 ;;
    *) fail "unknown option $argument (see --help)" ;;
  esac
done
prefix=${prefix%/}
[[ $prefix == /?* ]] || fail "the prefix has to be a full path below /, not '$prefix'"

bin=$prefix/bin
share=$prefix/share
entry=$share/applications/petalstat.desktop
icons=$share/icons/hicolor

# The desktop looks for new icons when this folder has changed, or in its list of them where there is one.
refresh_icons() {
  [[ -d $icons ]] || return 0
  touch "$icons"
  if [[ -f $icons/icon-theme.cache ]] && command -v gtk-update-icon-cache > /dev/null; then
    gtk-update-icon-cache -q -t -f "$icons" || true
  fi
}

if [[ -n $uninstall ]]; then
  # "Start at login" is the user's own setting. It goes too if it starts the program that is removed here.
  login=${XDG_CONFIG_HOME:-${HOME:-}/.config}/autostart/petalstat.desktop
  if [[ -f $login ]] && grep -qF "\"$bin/petalstat" "$login"; then rm -f "$login"; fi
  rm -f "$bin/petalstat" "$bin/petalstat-sensors" "$entry" "$icons"/*/apps/petalstat.png
  rm -rf "$share/petalstat"
  refresh_icons
  echo "PetalStat is removed from $prefix."
  settings=${XDG_CONFIG_HOME:-${HOME:-}/.config}/petalstat
  if [[ -d $settings ]]; then echo "Your settings are still in $settings."; fi
  exit 0
fi

cd "$(dirname "${BASH_SOURCE[0]}")"
for file in petalstat "$start" petalstat.desktop data icons; do
  [[ -e $file ]] || fail "$file is not in $PWD: run this from the unpacked PetalStat folder"
done
# Before anything is copied: does the program run here at all? It says itself what is missing.
"./$start" --list-themes > /dev/null || fail "$start does not run on this system"

# A path as the Exec line of a desktop entry wants it (the same rules as in src/platform/linux/autostart.rs): in quotes,
# with " ` $ \ escaped, all backslashes doubled once more, and % doubled.
quoted() {
  local path=$1 out='' c i
  local escape="\\\\" # two backslashes: one for the quotes, doubled
  for ((i = 0; i < ${#path}; i++)); do
    c=${path:i:1}
    case $c in
      \\) out+=$escape$escape ;;
      \" | \` | \$) out+=$escape$c ;;
      %) out+='%%' ;;
      *) out+=$c ;;
    esac
  done
  printf '"%s"' "$out"
}

update=
if [[ -e $bin/petalstat ]]; then update=1; fi
for program in petalstat petalstat-sensors; do
  if [[ -f $program ]]; then install -D -m 755 "$program" "$bin/$program"; fi
done
rm -rf "$share/petalstat"
mkdir -p "$share/petalstat" "$(dirname "$entry")"
cp -R data "$share/petalstat/data"
for licence in LICENSE.txt NOTICE.txt THIRD-PARTY-NOTICES.txt rust-std-COPYRIGHT.html; do
  if [[ -f $licence ]]; then cp "$licence" "$share/petalstat/"; fi
done
chmod -R u+w,go-w,a+rX "$share/petalstat"
for icon in icons/hicolor/*/apps/petalstat.png; do
  install -D -m 644 "$icon" "$share/$icon"
done
# With the full path: the folder may not be among those the desktop looks for programs in.
program=$(quoted "$bin/$start")
while IFS= read -r line; do
  if [[ $line == Exec=petalstat* ]]; then line="Exec=$program${line#Exec=petalstat}"; fi
  printf '%s\n' "$line"
done < petalstat.desktop > "$entry"
chmod 644 "$entry"
refresh_icons

# "Start at login" may have been switched on in another copy, such as the one in this folder: from now on it starts the
# installed one. Whether the desktop has it switched on or off stays as it is.
login=${XDG_CONFIG_HOME:-${HOME:-}/.config}/autostart/petalstat.desktop
installed=$(quoted "$bin/petalstat")
other='^Exec="?[^"]*/petalstat(-sensors)?"? --start-minimized$'
if [[ -f $login && -w $login ]] && grep -qE "$other" "$login" && ! grep -qF "${installed%\"}" "$login"; then
  lines=
  while IFS= read -r line || [[ -n $line ]]; do
    if [[ $line =~ $other ]]; then line="Exec=$program --start-minimized"; fi
    lines+=$line$'\n'
  done < "$login"
  printf '%s' "$lines" > "$login"
  echo "The entry for \"Start at login\" now points to the installed PetalStat."
fi

echo "PetalStat is installed in $prefix. Start it from the application menu, or with $bin/$start"
if [[ -n $update ]]; then echo "If it is running now, quit it and start it again to use this version."; fi
