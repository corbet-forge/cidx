#!/usr/bin/env bash
# The files of a cidx release, made by the release run (`cidr release build`; the tests ran on the commit):
#   leakscan    leak-scan, finds private values from a pattern file the caller supplies
#   guard       cidx-guard, the forge's pre-receive guards in one program
#   cidx        cidx, unified exchange check (private values, built-in secrets, licence compliance)
#   cflk        cflk, locks folders and files inside a repository
# Each file is one static x86_64 Linux binary (musl, linked by the toolchain's own rust-lld), named
# <binary>-v<version>-x86_64-unknown-linux-musl. The version and the output directory come from the release run;
# promotion adds SHA256SUMS. None of the crates links C code (the -sys crates in Cargo.lock are declarations only), so no C compiler for
# musl is needed. None of the three binaries has a --version flag (leak-scan and cidx disable it; cidx-guard takes a hook name),
# so leak-scan is checked by --help, cidx by --help and check --help, and cidx-guard by the usage line it prints with no arguments.
set -euo pipefail
: "${CIDR_RELEASE_DIR:?run by cidr release build}"
: "${CIDR_RELEASE_VERSION:?run by cidr release build}"
: "${CIDR_RELEASE_PROGRAM:?run by cidr release build}"
target=x86_64-unknown-linux-musl
# The released programs, as program:directory:package:binary (every package of the list must say the release's version).
# cidr hands one program per build (`CIDR_RELEASE_PROGRAM` is that program's name in .ci/release.toml); only it is built.
all_programs=(leakscan:leakscan:leakscan:leak-scan guard:guard:guard:cidx-guard cidx:check:check:cidx cflk:lock:cflk:cflk)
programs=()
for program in "${all_programs[@]}"; do
  [ "${program%%:*}" = "$CIDR_RELEASE_PROGRAM" ] && programs+=("$program")
done
[ "${#programs[@]}" -eq 1 ] || { echo "CIDR_RELEASE_PROGRAM=$CIDR_RELEASE_PROGRAM names no released program" >&2; exit 1; }
root=$(git rev-parse --show-toplevel)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
git -C "$root" archive HEAD | tar -x -C "$work"
export CARGO_TARGET_DIR="$work/target"

# Nothing of the job's environment may change the release's bytes: the same commit must give the same file on a runner slot and on a
# workstation (a reviewer's rebuild compares the checksum). A runner slot's environment carries CARGO_INCREMENTAL=1 (a cache profile;
# incremental compilation cuts the code into other codegen units) and a compiler-cache RUSTC_WRAPPER (a compiler cache rewrites the source paths that
# end up in the binary); both are fixed here, whatever the environment says.
export CARGO_INCREMENTAL=0
export RUSTC_WRAPPER='' RUSTC_WORKSPACE_WRAPPER='' CARGO_BUILD_RUSTC_WRAPPER='' CARGO_BUILD_RUSTC_WORKSPACE_WRAPPER=''

# The locked sources are fetched first, so that every directory the build reads from exists when the path prefixes are listed below
# (a cargo home that has never built this tree holds none of them yet, and its paths would stay in the binary).
(cd "$work" && cargo fetch --locked --target "$target")

sysroot=$(rustc --print sysroot)
host=$(rustc -vV | sed -n 's/^host: //p')
cargo_home=${CARGO_HOME:-$HOME/.cargo}
# Build paths end up in panic messages: map every local prefix to a neutral one, so the binary names no machine.
remap=(--remap-path-prefix="$work=/src" --remap-path-prefix="$sysroot=/rustc")
for src in "$cargo_home"/registry/src/*/ "$cargo_home"/git/checkouts/; do
  [ -d "$src" ] && remap+=(--remap-path-prefix="${src%/}=/cargo")
done
export CARGO_TARGET_X86_64_UNKNOWN_LINUX_MUSL_LINKER="$sysroot/lib/rustlib/$host/bin/rust-lld"
export CARGO_TARGET_X86_64_UNKNOWN_LINUX_MUSL_RUSTFLAGS="-C linker-flavor=ld.lld -C target-feature=+crt-static -C strip=symbols ${remap[*]}"

for program in "${programs[@]}"; do
  rest=${program#*:}
  dir=${rest%%:*}
  grep -q "^version = \"$CIDR_RELEASE_VERSION\"$" "$work/$dir/Cargo.toml" || { echo "$dir/Cargo.toml does not say version $CIDR_RELEASE_VERSION" >&2; exit 1; }
done
# The toolchain is part of what the checksum means: say which one made this file.
rustc -vV >&2
cd "$work"
packages=()
for program in "${programs[@]}"; do rest=${program#*:}; rest=${rest#*:}; packages+=(-p "${rest%%:*}"); done
cargo build --locked --release --target "$target" "${packages[@]}"
for program in "${programs[@]}"; do
  bin=${program##*:}
  out="$CIDR_RELEASE_DIR/$bin-v${CIDR_RELEASE_VERSION}-$target"
  install -m 0755 "$CARGO_TARGET_DIR/$target/release/$bin" "$out"
  # A release binary must be static and carry no build path.
  file -b "$out" | grep -q 'static' || { echo "$out is not statically linked: $(file -b "$out")" >&2; exit 1; }
  if grep -a -q -E "$work|$cargo_home|$sysroot" "$out"; then echo "a build path is left in $out" >&2; exit 1; fi
  # It must start. None of the binaries has --version (leak-scan and cidx disable the flag; cidx-guard takes a hook name):
  # leak-scan answers --help with its usage line (exit 0), cidx answers --help and check --help (exit 0),
  # cidx-guard with no arguments prints its usage line (exit 2).
  if [ "$bin" = "cidx-guard" ]; then
    rc=0
    msg=$(env -i "$out" 2>&1 >/dev/null) || rc=$?
    { { [ "$rc" = 2 ]; } && printf '%s' "$msg" | grep -q 'usage'; } || { echo "$out does not start as expected (exit $rc): $msg" >&2; exit 1; }
  elif [ "$bin" = "cflk" ]; then
    [ "$(env -i "$out" --version)" = "cflk $CIDR_RELEASE_VERSION" ] || { echo "$out --version does not say cflk $CIDR_RELEASE_VERSION" >&2; exit 1; }
  elif [ "$bin" = "cidx" ]; then
    env -i "$out" --help 2>/dev/null | grep -q 'Usage: cidx' || { echo "$out --help does not print its usage line" >&2; exit 1; }
    env -i "$out" check --help 2>/dev/null | grep -q 'Usage: cidx check' || { echo "$out check --help does not print its usage line" >&2; exit 1; }
  else
    env -i "$out" --help 2>/dev/null | grep -q 'Usage: leak-scan' || { echo "$out --help does not print its usage line" >&2; exit 1; }
  fi
done
