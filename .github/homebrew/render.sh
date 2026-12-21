#!/usr/bin/env bash
# The Homebrew formula of a release, on standard output.
#
#   render.sh VERSION SHA256SUMS [BASE_URL]
#
#   VERSION     X.Y.Z, as in Cargo.toml
#   SHA256SUMS  the file the release workflow writes: `<sum>  <tarball>` a line
#   BASE_URL    where the tarballs are; default: the GitHub release of that
#               version. Another one (file:///…) is for trying a formula
#               before the release exists.
#
# By hand, when the workflow could not push (no token):
#   curl -fsSLO https://github.com/ariva/tools-ghh/releases/download/release-vX.Y.Z/SHA256SUMS
#   .github/homebrew/render.sh X.Y.Z SHA256SUMS > ../homebrew-tap/Formula/ghh.rb
set -euo pipefail

version=${1:?usage: render.sh VERSION SHA256SUMS [BASE_URL]}
sums=${2:?usage: render.sh VERSION SHA256SUMS [BASE_URL]}
base=${3:-https://github.com/ariva/tools-ghh/releases/download/release-v$version}
[[ $version =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || { echo "not a version: $version" >&2; exit 2; }
[ -f "$sums" ] || { echo "no file: $sums" >&2; exit 2; }

here=$(cd "$(dirname "$0")" && pwd)
formula=$(sed -e "s|@BASE@|$base|g" -e "s|@VERSION@|$version|g" "$here/ghh.rb.tmpl")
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
