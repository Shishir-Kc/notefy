#!/bin/sh
# Installs (or updates) Notefy for the current user. No root needed.
#   Linux:    curl -fsSL https://notefy.shishirkhatri.com.np/install.sh | sh
#   Windows:  irm https://notefy.shishirkhatri.com.np/install.ps1 | iex      (PowerShell)
set -eu

SITE=https://notefy.shishirkhatri.com.np
# where the release files are: an address or a folder (Notefy's own update uses one)
FILES=${NOTEFY_FILES:-https://github.com/Shishir-Kc/notefy/releases/latest/download}
ARCHIVE=notefy-linux-x86_64.tar.gz

fail() {
	echo "notefy: $*" >&2
	exit 1
}

fetch() { # url file
	if [ -f "$1" ]; then
		cp "$1" "$2"
	elif command -v curl >/dev/null; then
		curl -fsSL --retry 2 -o "$2" "$1"
	elif command -v wget >/dev/null; then
		wget -qO "$2" "$1"
	else
		fail "needs curl or wget"
	fi || fail "can't download $1"
}

# everything is in here and called on the last line, so a cut-off download runs nothing
main() {
	case $(uname -s) in
	Linux) ;;
	MINGW* | MSYS* | CYGWIN*) # Git Bash and the like: hand over to the Windows installer
		exec powershell.exe -NoProfile -ExecutionPolicy Bypass -Command "irm $SITE/install.ps1 | iex"
		;;
	*) fail "only Linux and Windows are supported" ;;
	esac
	case $(uname -m) in
	x86_64 | amd64) ;;
	*) fail "only 64-bit Intel/AMD computers are supported (this is $(uname -m))" ;;
	esac
	[ -n "${HOME:-}" ] || fail "HOME is not set"

	bin=$HOME/.local/bin
	share=${XDG_DATA_HOME:-$HOME/.local/share}
	tmp=$(mktemp -d)
	trap 'rm -rf "$tmp"' EXIT
	trap 'exit 1' INT TERM HUP

	echo "Downloading Notefy..."
	fetch "$FILES/$ARCHIVE" "$tmp/$ARCHIVE"
	fetch "$FILES/SHA256SUMS" "$tmp/SHA256SUMS"
	(cd "$tmp" && grep " $ARCHIVE\$" SHA256SUMS | sha256sum -c - >/dev/null 2>&1) ||
		fail "the download is damaged (checksum mismatch), try again"
	tar xzf "$tmp/$ARCHIVE" -C "$tmp"
	if missing=$(ldd "$tmp/notefy" 2>&1 | grep "not found"); then
		fail "this system is too old or lacks libraries:
$missing"
	fi

	mkdir -p "$bin" "$share/applications" "$share/icons/hicolor/256x256/apps"
	# copied next to it and moved over: also works while Notefy is running
	cp "$tmp/notefy" "$bin/.notefy.new"
	chmod 755 "$bin/.notefy.new"
	mv -f "$bin/.notefy.new" "$bin/notefy"
	cp "$tmp/logo.png" "$share/icons/hicolor/256x256/apps/notefy.png"
	# named like the window's app id, so the desktop finds the icon
	cat >"$share/applications/Notefy.desktop" <<END
[Desktop Entry]
Type=Application
Name=Notefy
Comment=Markdown notes
Exec="$bin/notefy"
Icon=notefy
Categories=Office;
StartupWMClass=Notefy
END
	command -v update-desktop-database >/dev/null && update-desktop-database -q "$share/applications" 2>/dev/null || true

	echo "Notefy is installed. Start it from your app menu, or run: $bin/notefy"
	case ":$PATH:" in
	*":$bin:"*) ;;
	*) echo "To start it by typing notefy, add $bin to your PATH." ;;
	esac
}

main "$@"
