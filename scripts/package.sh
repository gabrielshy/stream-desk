#!/usr/bin/env bash
# Builds Stream Desk in release mode and packs it for the stream laptop.
#
#   scripts/package.sh              build, then assemble dist/StreamDesk-<version>-<YYYYMMDD>/ and its .zip
#   scripts/package.sh --no-build   reuse the exe already in target-release (for re-packing only)
#
# Writes only under dist/ and into its own cargo target directory (target-release). Re-running on
# the same day replaces that day's folder and zip; other files in dist/ are left alone.
set -euo pipefail

die() { echo "package: ERROR: $*" >&2; exit 1; }
warn() { echo "package: warning: $*" >&2; }
say() { echo "package: $*"; }

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

BUILD=1
for a in "$@"; do
  case "$a" in
    --no-build) BUILD=0 ;;
    *) die "unknown option '$a' (only --no-build is accepted)" ;;
  esac
done

command -v cargo >/dev/null || die "cargo is not on the PATH"
command -v powershell >/dev/null || die "powershell is not on the PATH (needed to write the zip)"
command -v sha256sum >/dev/null || die "sha256sum is not on the PATH"

# ---- inputs that must exist -------------------------------------------------------------------
THEME_ZIP="stream-desk-demo-theme.zip"
PLUGIN="streamdeck-plugin/dist/com.streamdesk.deck.streamDeckPlugin"
README_SRC="scripts/read-me-first.txt"
OFL="app/assets/fonts/OFL.txt"
[ -f "app/Cargo.toml" ] || die "app/Cargo.toml not found (run from the repository)"
[ -f "$THEME_ZIP" ] || die "theme pack not found: $THEME_ZIP"
[ -f "$README_SRC" ] || die "read-me source not found: $README_SRC"

# ---- version ----------------------------------------------------------------------------------
PKGID="$(cargo pkgid --offline -p stream-desk)" || die "cargo could not resolve the stream-desk package"
VERSION="${PKGID##*[#@]}"
case "$VERSION" in
  [0-9]*.[0-9]*.[0-9]*) ;;
  *) die "could not read a version from '$PKGID'" ;;
esac
STAMP="$(date +%Y%m%d)"
NAME="StreamDesk-$VERSION-$STAMP"
say "packaging $NAME"

# ---- build ------------------------------------------------------------------------------------
export CARGO_TARGET_DIR="$ROOT/target-release"
EXE="$CARGO_TARGET_DIR/release/stream-desk.exe"
if [ "$BUILD" = 1 ]; then
  # Static C runtime: the exe then needs no Visual C++ redistributable on the stream laptop.
  # Set here only, so a normal `cargo build` in the repo is unaffected.
  export RUSTFLAGS="${RUSTFLAGS:-} -C target-feature=+crt-static"
  say "cargo build --release -p stream-desk (target-release; the first build takes a while)"
  if ! cargo build --release --offline -p stream-desk; then
    warn "offline build failed; retrying with network access (a crate may not be cached)"
    cargo build --release -p stream-desk || die "release build failed"
  fi
fi
[ -f "$EXE" ] || die "release exe not found: $EXE"

# ---- assemble ---------------------------------------------------------------------------------
DIST="$ROOT/dist"
OUT="$DIST/$NAME"
ZIP="$DIST/$NAME.zip"
mkdir -p "$DIST"
# Only ever remove this script's own output, and only inside dist/.
case "$OUT" in "$DIST"/StreamDesk-*) ;; *) die "refusing to clear '$OUT'" ;; esac
rm -rf -- "$OUT"
rm -f -- "$ZIP"
mkdir -p "$OUT/Theme packs"

cp "$EXE" "$OUT/StreamDesk.exe"
cp "$THEME_ZIP" "$OUT/Theme packs/$THEME_ZIP"
if [ -f "$PLUGIN" ]; then
  mkdir -p "$OUT/Stream Deck"
  cp "$PLUGIN" "$OUT/Stream Deck/"
else
  warn "Stream Deck plugin not found ($PLUGIN); the package will not contain it"
fi
sed 's/\r$//; s/$/\r/' "$README_SRC" > "$OUT/Read me first.txt"

# ---- licences ---------------------------------------------------------------------------------
# Neither cargo-about nor cargo-license is needed: `cargo tree` prints name, version and licence.
LIC="$OUT/LICENSES.txt"
{
  echo "Stream Desk $VERSION - third-party components"
  echo
  echo "This list names every Rust crate compiled into StreamDesk.exe, with its version and licence"
  echo "identifier as declared by its authors. The full licence texts are not included here; each is"
  echo "available from the crate's page on https://crates.io."
  echo
  echo "Fonts: IBM Plex Sans and IBM Plex Mono are licensed under the SIL Open Font License 1.1:"
  echo
  if [ -f "$OFL" ]; then sed 's/\r$//' "$OFL"; else echo "(licence text missing from this build: $OFL)"; fi
  echo
  echo "------------------------------------------------------------------------------"
  echo "Crates (name version : licence)"
  echo
} > "$LIC"
TREE="$(cargo tree --offline -p stream-desk -e normal --prefix none --target x86_64-pc-windows-msvc --format '{p}|{l}')" \
  || die "cargo tree failed; cannot list dependency licences"
printf '%s\n' "$TREE" \
  | sed -E 's/ \(\*\)//; s/ \((proc-macro)\)//; s/ \([^)]*\)\|/|/' \
  | grep -v '^sd-\|^stream-desk ' \
  | sort -u | awk -F'|' '{ printf "%s : %s\n", $1, ($2 == "" ? "(not declared)" : $2) }' >> "$LIC"
[ "$(wc -l < "$LIC")" -gt 40 ] || die "licence list looks empty: $LIC"
sed -i 's/\r$//; s/$/\r/' "$LIC"

# ---- zip --------------------------------------------------------------------------------------
winpath() { if command -v cygpath >/dev/null; then cygpath -w "$1"; else echo "$1"; fi; }
SRC_W="$(winpath "$OUT")"; ZIP_W="$(winpath "$ZIP")"
SD_SRC="$SRC_W" SD_ZIP="$ZIP_W" powershell -NoProfile -NonInteractive -Command '
  $ErrorActionPreference = "Stop"
  Add-Type -AssemblyName System.IO.Compression
  Add-Type -AssemblyName System.IO.Compression.FileSystem
  $src = $env:SD_SRC; $zip = $env:SD_ZIP
  $root = Split-Path $src -Leaf
  $z = [IO.Compression.ZipFile]::Open($zip, "Create")
  try {
    Get-ChildItem -LiteralPath $src -Recurse -File | ForEach-Object {
      $rel = $_.FullName.Substring($src.Length).TrimStart("\").Replace("\", "/")
      [void][IO.Compression.ZipFileExtensions]::CreateEntryFromFile($z, $_.FullName, "$root/$rel", "Optimal")
    }
  } finally { $z.Dispose() }
' || die "could not write $ZIP"
[ -s "$ZIP" ] || die "zip was not written: $ZIP"

# ---- report -----------------------------------------------------------------------------------
echo
say "folder: dist/$NAME"
( cd "$OUT" && find . -type f -printf '  %7s bytes  %p\n' | sort -k3 )
ZSIZE=$(wc -c < "$ZIP")
say "zip:    dist/$NAME.zip  ($ZSIZE bytes)"
say "sha256: $(sha256sum "$ZIP" | cut -d' ' -f1)"
