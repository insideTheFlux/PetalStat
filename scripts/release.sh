#!/usr/bin/env bash
# Builds the release archive for the system it runs on, in dist/: on Linux a .tar.gz with the programs and an install
# script, on macOS a .zip with PetalStat.app for Apple silicon and Intel. (For Windows there is scripts\release.ps1.)
#   scripts/release.sh [--basic-only] [--skip-checks] [--allow-dirty] [--max-glibc=2.35]
#
# In order, stopping at the first problem:
#  1. Refuses uncommitted changes (the archive should match a commit), unless --allow-dirty.
#  2. Runs the quality gates (fmt, clippy and tests, also for the `sensors` build), unless --skip-checks.
#  3. Checks that THIRD-PARTY-NOTICES.txt names every library in this system's programs. (Only
#     scripts/third-party-notices.ps1 writes that file; it needs PowerShell.)
#  4. Builds with `cargo build --release --locked` in target/dist, so target/release (where a copy may be running) is
#     not touched, and checks that the programs answer --list-themes.
#     Linux: the standard program and, unless --basic-only, the `sensors` one. They run only where the C library is as
#     new as the one they were built with, more or less: --max-glibc makes a program that needs a newer one an error.
#     macOS: the standard program for both processors, joined into one.
#  5. Stages <bin>-<version>/ with a README.txt (written here), the licences and the Rust standard library's notices,
#     the Lotus and Plumeria frames, and the icons (drawn by examples/make_icon.rs). Linux: also the install script,
#     the menu entry and SHA256SUMS.txt. macOS: all but the README is inside PetalStat.app.
#  6. Packs the folder to dist/<bin>-<version>-<system> and writes the archive's checksum next to it.
# Nothing is uploaded or published. The Mac app is only signed "ad hoc", which Apple silicon asks for: it takes an Apple
# developer account to make an app that macOS opens without a warning.
set -euo pipefail
export LC_ALL=C
umask 022
cd "$(dirname "${BASH_SOURCE[0]}")/.."
repo=$(pwd -P)

say() { printf '== %s\n' "$*"; }
fail() { printf 'release.sh: %s\n' "$*" >&2; exit 1; }
sha256() { if command -v sha256sum > /dev/null; then sha256sum "$@"; else shasum -a 256 "$@"; fi; }
# The oldest and the newest of the version numbers on the input.
oldest() { sort -t . -k 1,1n -k 2,2n -k 3,3n | head -n 1; }
newest() { sort -t . -k 1,1n -k 2,2n -k 3,3n | tail -n 1; }

basic_only='' skip_checks='' allow_dirty='' max_glibc=''
for argument in "$@"; do
  case $argument in
    --basic-only) basic_only=1 ;;
    --skip-checks) skip_checks=1 ;;
    --allow-dirty) allow_dirty=1 ;;
    --max-glibc=*) max_glibc=${argument#--max-glibc=} ;;
    *) fail "unknown option $argument" ;;
  esac
done

# Names from the sources, so the script follows a rename.
version=$(sed -n 's/^version *= *"\(.*\)"$/\1/p' Cargo.toml | head -n 1)
bin=$(sed -n '/^\[\[bin\]\]/,/^name/s/^name *= *"\(.*\)"$/\1/p' Cargo.toml)
display=$(sed -n 's/^pub const APP_NAME: &str = "\(.*\)";$/\1/p' src/lib.rs)
[[ -n $version && -n $bin && -n $display ]] || fail "could not find the version and the names in the sources"
host=$(rustc -vV | sed -n 's/^host: //p')
case $(uname -s) in
  Linux) system=linux-$(uname -m) targets=$host ;;
  Darwin) system=macos-universal targets='aarch64-apple-darwin x86_64-apple-darwin' ;;
  *) fail "this is for Linux and macOS; on Windows use scripts\\release.ps1" ;;
esac
folder=$bin-$version
say "$display $version ($bin) for $system"

# 1. A clean working tree.
dirty=$(git status --porcelain)
if [[ -n $dirty && -z $allow_dirty ]]; then
  fail "uncommitted changes:"$'\n'"$dirty"$'\n'"Commit them first, or pass --allow-dirty."
fi
commit=$(git rev-parse --short HEAD)
if [[ -n $dirty ]]; then commit="$commit with uncommitted changes"; fi

# 2. Quality gates.
step() { say "$*"; "$@"; }
if [[ -z $skip_checks ]]; then
  step cargo fmt --check
  step cargo clippy -q --all-targets -- -D warnings
  step cargo test -q
  step cargo clippy -q --all-targets --features sensors -- -D warnings
  step cargo test -q --features sensors
fi

# 3. Third-party notices.
say THIRD-PARTY-NOTICES.txt
libraries() {
  local target
  for target in $targets; do
    # The program itself is listed too, with the path of its folder.
    cargo tree -e normal --target "$target" --all-features --prefix none --format '{p}' | grep -vF "($repo)"
  done | sed -n 's/^\([^ ]*\) v\([^ ]*\).*/\1 \2/p' | sort -u
}
named() { awk '/^=====+$/ { if ((getline) > 0) print $1, $2 }' THIRD-PARTY-NOTICES.txt | sort -u; }
wanted=$(libraries)
[[ -n $wanted ]] || fail "cargo tree lists no libraries"
unnamed=$(comm -23 <(printf '%s\n' "$wanted") <(named))
if [[ -n $unnamed ]]; then
  fail "THIRD-PARTY-NOTICES.txt does not name:"$'\n'"$unnamed"$'\n'"Run scripts/third-party-notices.ps1 and commit the file."
fi

# 4. Build.
out=$repo/target/dist
stage=$out/stage/$folder
rm -rf "$out/stage"
mkdir -p "$stage"
# Without the symbols, which only a debugger needs. (On Windows they are in a file of their own.)
export CARGO_PROFILE_RELEASE_STRIP=symbols
build() { step cargo build -q --release --locked --target-dir "$out" "$@"; }
answers() {
  local themes
  themes=$("$1" --list-themes) || fail "$1 does not run"
  [[ $themes == *bloom* ]] || fail "$1 --list-themes did not answer: '$themes'"
}
if [[ $system == macos-* ]]; then
  # The oldest macOS it starts on: sysinfo needs `kIOMainPortDefault`, which came with macOS 12.
  export MACOSX_DEPLOYMENT_TARGET=12.0
  installed=$(rustup target list --installed)
  slices=()
  for target in $targets; do
    grep -qx "$target" <<< "$installed" || fail "Rust cannot build for $target yet: rustup target add $target"
    build --target "$target"
    slices+=("$out/$target/release/$bin")
  done
  app=$stage/$display.app/Contents
  mkdir -p "$app/MacOS" "$app/Resources"
  lipo -create -output "$app/MacOS/$bin" "${slices[@]}"
  lipo -info "$app/MacOS/$bin"
  answers "$app/MacOS/$bin"
  papers=$app/Resources
  # What is built for this Mac already is used again for the icons.
  icon_target=(--target "$host")
else
  icon_target=()
  build
  cp "$out/release/$bin" "$stage/$bin"
  if [[ -z $basic_only ]]; then
    build --features sensors
    cp "$out/release/$bin" "$stage/$bin-sensors"
  fi
  glibc=
  for program in "$stage/$bin"*; do
    answers "$program"
    # Versions marked WEAK are only used where they exist.
    needs=$(readelf -W -V "$program" | sed -n 's/.*Name: GLIBC_\([0-9.]*\) .*Flags: none.*/\1/p')
    glibc=$(printf '%s\n%s\n' "$glibc" "$needs" | newest)
  done
  say "needs glibc $glibc or newer"
  if [[ -n $max_glibc && $(printf '%s\n%s\n' "$glibc" "$max_glibc" | oldest) != "$glibc" ]]; then
    fail "that is newer than $max_glibc: build it on an older system"
  fi
  papers=$stage
fi

# 5. Stage the rest.
say staging
cp LICENSE "$papers/LICENSE.txt"
cp NOTICE "$papers/NOTICE.txt"
cp THIRD-PARTY-NOTICES.txt "$papers/"
rust_notices=$(rustc --print sysroot)/share/doc/rust/COPYRIGHT-library.html
[[ -f $rust_notices ]] || fail "the Rust standard library's notices are missing: $rust_notices"
cp "$rust_notices" "$papers/rust-std-COPYRIGHT.html"
mkdir "$papers/data"
for theme in lotus plumeria; do
  # Lotus and Plumeria ship with every release: their frames are required.
  [[ -n $(find "data/$theme" -name '*.jpg' 2> /dev/null | head -n 1) ]] || fail "no $theme frames in data/$theme"
  cp -R "data/$theme" "$papers/data/$theme"
done
cargo run -q --release --locked --target-dir "$out" "${icon_target[@]}" --example make_icon -- "$out/stage/icons" > /dev/null
built="Version $version, commit $commit, built $(date -u +%Y-%m-%d) (UTC) with $(rustc --version)."
licences="  LICENSE.txt and NOTICE.txt  this program (MIT), with the original's copyright notice
  THIRD-PARTY-NOTICES.txt     the libraries it is built with and the Ubuntu Sans font
  rust-std-COPYRIGHT.html     the Rust standard library"
intro="$display draws your computer as a living flower: one petal per CPU thread, with the load, RAM and GPU drawn
live, in four themes (Bloom, Ridge, Lotus, Plumeria). It is a Rust port of CPU Bloom by David Carr
(https://github.com/dgcarr/cpu-bloom, MIT licence)."
keys="  Keys: H info panel, P or Space pause, N next theme, A always on top, S screenshot (saved in Pictures),
  T trails (Bloom), Esc closes. The Menu button (top right) has the themes and Preferences (Start at login,
  Always on top)."

if [[ $system == macos-* ]]; then
  cp "$out/stage/icons/PetalStat.icns" "$app/Resources/PetalStat.icns"
  sed -e "s/@VERSION@/$version/" -e "s/@MACOS@/$MACOSX_DEPLOYMENT_TARGET/" packaging/macos/Info.plist > "$app/Info.plist"
  plutil -lint "$app/Info.plist"
  cat > "$stage/README.txt" << END
$display $version for macOS $MACOSX_DEPLOYMENT_TARGET or newer (Apple silicon and Intel)

$intro

INSTALLING

  Drag $display into the Applications folder.
  The app is not registered with Apple, so on its first start macOS says that it cannot check it. Close that message,
  open System Settings > Privacy & Security, scroll down and click "Open Anyway".

USING IT

$keys
  The icon in the menu bar has the same actions. "Minimize to tray" leaves only that icon; its Show $display brings the
  window back.
  Show Overlay in the icon's menu leaves a small flower that stays on top: drag it to move it, scroll to resize it,
  N changes the theme, Esc closes it.

WHAT IT WRITES, AND REMOVING IT

  Settings: ~/Library/Application Support/$display/ (theme, window size, overlay position). Start at login adds
  ~/Library/LaunchAgents/io.github.insidetheflux.petalstat.plist, only while it is switched on. To remove the program:
  switch Start at login off, quit it, and delete the app and that settings folder.

LICENCES

  In the app (right click > Show Package Contents), in Contents/Resources:
$licences

BUILD

  $built
END
  codesign --force --sign - "$stage/$display.app"
  codesign --verify --strict "$stage/$display.app"
else
  mv "$out/stage/icons" "$stage/icons"
  rm "$stage/icons/PetalStat.icns"
  cp packaging/linux/install.sh packaging/linux/petalstat.desktop "$stage/"
  if [[ -z $basic_only ]]; then
    programs="  $bin            The standard version. The info panel shows the CPU, threads and cores, the load, RAM and the GPU.
  $bin-sensors    Adds a line for the CPU (load and temperature) and one for the fans, where the system reports them.
  Both use the same settings, and one runs at a time."
  else
    programs="  $bin            The info panel shows the CPU, threads and cores, the load, RAM and the GPU."
  fi
  cat > "$stage/README.txt" << END
$display $version for Linux ($(uname -m), glibc $glibc or newer)

$intro

THE PROGRAMS

$programs

INSTALLING

  ./$bin runs from this folder as it is. To have it in the application menu:
    ./install.sh                            installs it in ~/.local, for you alone, without root
    ./install.sh --sensors                  the same, and the menu entry starts $bin-sensors
    sudo ./install.sh --prefix=/usr/local   installs it for every account
    ./install.sh --uninstall                removes it again
  With a glibc older than 2.39 a terminal shows a line about a "weak version" at the start. It is harmless.

USING IT

$keys
  The tray icon has the same actions; click it (on GNOME: twice) to bring the window back. GNOME shows tray icons only
  with an extension such as AppIndicator, which Ubuntu has built in. Without a tray the window is minimised as usual.
  Show Overlay in the tray icon's menu, or $bin --overlay, leaves a small flower that stays on top: drag it to
  move it, scroll to resize it, N changes the theme, Esc closes it.

  Graphics go through Vulkan, or OpenGL where there is no Vulkan. On Wayland the window goes through XWayland, because
  a program cannot place, hide or keep on top a window of Wayland's own. Without XWayland it opens such a window, and
  does without these and without the tray icon.

WHAT IT WRITES

  Settings: ~/.config/petalstat/ (theme, window size, overlay position). Start at login adds
  ~/.config/autostart/petalstat.desktop, only while it is switched on.

LICENCES

$licences

BUILD

  $built
  SHA256SUMS.txt lists the files' checksums: sha256sum -c SHA256SUMS.txt
END
  (cd "$stage" && find . -type f ! -name SHA256SUMS.txt | sed 's|^\./||' | sort | tr '\n' '\0' | xargs -0 sha256sum) > "$out/stage/sums"
  mv "$out/stage/sums" "$stage/SHA256SUMS.txt"
fi

# 6. Pack, with the folder at the archive's root.
mkdir -p dist
if [[ $system == macos-* ]]; then
  archive=$folder-$system.zip
  rm -f "dist/$archive"
  # Unlike zip, ditto keeps everything the signature covers.
  ditto -c -k --norsrc --keepParent "$stage" "dist/$archive"
else
  archive=$folder-$system.tar.gz
  tar -C "$out/stage" --owner=0 --group=0 --numeric-owner --sort=name -czf "dist/$archive" "$folder"
fi
(cd dist && sha256 "$archive" > "$archive.sha256")
say "done"
ls -l "dist/$archive"
cat "dist/$archive.sha256"
