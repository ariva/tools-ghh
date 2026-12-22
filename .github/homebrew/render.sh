#!/usr/bin/env bash
# The Homebrew formula of a release, on standard output.
#
#   render.sh [--rc] VERSION SHA256SUMS [BASE_URL]
#
#   --rc        the formula `ghh-rc` (release candidates) and not `ghh`. It
#               installs the same binary, so it conflicts with `ghh`.
#   VERSION     X.Y.Z, as in Cargo.toml; with --rc also X.Y.Z-rc.N, the tag
#               of a candidate without `release-v`. The tarballs carry
#               X.Y.Z in their names either way.
#   SHA256SUMS  the file the release workflow writes: `<sum>  <tarball>` a line
#   BASE_URL    where the tarballs are; default: the GitHub release of that
#               version. Another one (file:///…) is for trying a formula
#               before the release exists.
#
# By hand, when the workflow could not push (no token):
#   curl -fsSLO https://github.com/ariva/tools-ghh/releases/download/release-vX.Y.Z/SHA256SUMS
#   .github/homebrew/render.sh X.Y.Z SHA256SUMS > ../homebrew-tap/Formula/ghh.rb
#   .github/homebrew/render.sh --rc X.Y.Z SHA256SUMS > ../homebrew-tap/Formula/ghh-rc.rb
set -euo pipefail

usage='usage: render.sh [--rc] VERSION SHA256SUMS [BASE_URL]'
rc=false
if [ "${1:-}" = --rc ]; then
    rc=true
    shift
fi
full=${1:?$usage}
sums=${2:?$usage}
base=${3:-https://github.com/ariva/tools-ghh/releases/download/release-v$full}
# The version of the binary and of the tarballs: without the candidate part.
version=${full%-rc.*}
if $rc; then
    [[ $full =~ ^[0-9]+\.[0-9]+\.[0-9]+(-rc\.[0-9]+)?$ ]] || { echo "not a version: $full" >&2; exit 2; }
else
    [[ $full =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || { echo "not a version: $full (a candidate needs --rc)" >&2; exit 2; }
fi
[ -f "$sums" ] || { echo "no file: $sums" >&2; exit 2; }

here=$(cd "$(dirname "$0")" && pwd)
formula=$(sed -e "s|@BASE@|$base|g" -e "s|@VERSION@|$version|g" "$here/ghh.rb.tmpl")
class=Ghh rc_version='' rc_conflict=''
if $rc; then
    class=GhhRc
    # brew reads X.Y.Z from the address; a candidate must say which one it
    # is, or `brew upgrade` sees no difference between two of them. Not for
    # a release: brew audit refuses a version the address gives already.
    [ "$full" = "$version" ] || rc_version=$'\n'"  version \"$full\""
    rc_conflict=$'\n\n'"  conflicts_with \"ariva/tap/ghh\", because: \"both install the ghh binary\""
fi
formula=${formula//@CLASS@/$class}
formula=${formula//$'\n'@RC_VERSION@/$rc_version}
formula=${formula//$'\n'@RC_CONFLICT@/$rc_conflict}
for target in aarch64-apple-darwin x86_64-apple-darwin aarch64-unknown-linux-musl x86_64-unknown-linux-musl; do
    # A tarball that is missing from the sums must stop the release, not
    # reach the tap as a formula that cannot install.
    sum=$(awk -v file="ghh-$version-$target.tar.gz" '$2 == file || $2 == "*" file { print $1 }' "$sums")
    [[ $sum =~ ^[0-9a-f]{64}$ ]] || { echo "no sha256 of ghh-$version-$target.tar.gz in $sums" >&2; exit 1; }
    formula=${formula//@SHA_$target@/$sum}
done
# Nothing of the template may be left unfilled.
if grep -q '@[A-Za-z_-]*@' <<<"$formula"; then
    echo "placeholders left in the formula:" >&2
    grep -n '@[A-Za-z_-]*@' <<<"$formula" >&2
    exit 1
fi
printf '%s\n' "$formula"
