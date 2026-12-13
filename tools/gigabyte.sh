#!/usr/bin/env bash
# Run builds and tests in the sharpr/ directory of a gigabyte source snapshot.
set -euo pipefail

usage() {
  echo "Usage: $0 [--host HOST] -- COMMAND [ARG ...]"
  echo "       $0 [--host HOST] --release OUTPUT [COMMIT]"
  echo "       $0 [--host HOST] --bench OUTPUT     # release build for tools/gigabyte-baseline.sh"
  echo "       $0 [--host HOST] --flatpak OUTPUT"
}

host=gigabyte
if [[ ${1:-} == --host && $# -ge 2 ]]; then
  host=$2
  shift 2
fi
case ${1:-} in
  --help|-h) usage; exit 0 ;;
  --) mode=run; shift; (($#)) || { usage >&2; exit 2; } ;;
  --release|--bench|--flatpak)
    mode=${1#--}; shift
    if (($# != 1)) && [[ $mode != release || $# != 2 ]]; then
      usage >&2; exit 2
    fi
    output=$1; shift
    [[ $output == /* ]] || output="$PWD/$output"
    ;;
  *) usage >&2; exit 2 ;;
esac

root=$(git -C "$(dirname -- "${BASH_SOURCE[0]}")" rev-parse --show-toplevel)
cd "$root"
key=$(printf '%s' "$root" | sha256sum | cut -c1-16)
commit=
if [[ $mode != run ]]; then
  commit=$(git rev-parse HEAD)
  if [[ -n $(git status --porcelain --untracked-files=all) ]]; then
    echo 'Commit or stash changes first: the release build must match a commit.' >&2
    exit 1
  fi
  if [[ ${1:-$commit} != "$commit" ]]; then
    echo 'HEAD changed before the remote release build started.' >&2
    exit 1
  fi
  shift "$#"
fi

remote_script=$(cat <<'BASH'
set -euo pipefail
umask 077
build="$HOME/build/sharpr-remote"
workspace="$build/$1"
mode=$2
commit=$3
shift 3
mkdir -p "$build"
exec 9>"$build/job.lock"
if ! flock -n 9; then
  echo 'A Sharpr job is already running on this host. Retry when it finishes.' >&2
  exit 1
fi
if pgrep -x cargo >/dev/null || pgrep -x rustc >/dev/null; then
  echo 'Cargo or rustc is already running on this host. Retry when it finishes.' >&2
  exit 1
fi
available=$(awk '/^MemAvailable:/ { print int($2 / 1024) }' /proc/meminfo)
if ((available < 16384)); then
  echo "Sharpr needs 16384 MiB available before starting; only $available MiB available." >&2
  exit 1
fi

incoming=$(mktemp -d "$build/incoming.XXXXXXXX")
trap 'rm -rf -- "$incoming"' EXIT
tar -xf - -C "$incoming"
mkdir -p "$workspace/source"
# Keep Cargo outside the source mirror and preserve the Flatpak builder state.
rsync -rlpc --delete --exclude=/sharpr/packaging/.flatpak-builder/ \
  --exclude=/sharpr/packaging/build-dir/ --exclude=/sharpr/packaging/repo/ \
  "$incoming/" "$workspace/source/"
cd "$workspace/source/sharpr"
export PATH="$HOME/.cargo/bin:$HOME/.local/bin:$PATH"
export CARGO_TARGET_DIR="$workspace/target" CARGO_BUILD_JOBS=8 CMAKE_BUILD_PARALLEL_LEVEL=8
case $mode in
  release|bench)
    echo "Building $mode $commit on $(hostname)" >&2
    features=()
    [[ $mode == release ]] || features=(--features bench-script)
    cargo build --release --locked "${features[@]}" </dev/null >&2
    cat "$CARGO_TARGET_DIR/release/sharpr"
    ;;
  flatpak)
    echo "Building Flatpak $commit on $(hostname)" >&2
    if ! flatpak info --show-ref org.gnome.Sdk//50 >/dev/null ||
       ! flatpak info --show-ref org.gnome.Platform//50 >/dev/null; then
      echo 'Install the GNOME 50 Platform, SDK and matching rust-stable extension on this host first.' >&2
      exit 1
    fi
    cd packaging
    cp -a "$incoming/sharpr" .flatpak-source
    printf '%s\n' "$commit" > .flatpak-source/COMMIT
    # Flatpak otherwise asks systemd's private socket to move sandboxed
    # builds into an app scope outside the Sharpr resource limits.
    sudo -n unshare --mount --propagation private bash -ec '
      uid=$1
      mount -t tmpfs -o mode=0755,size=4k tmpfs "/run/user/$uid/systemd"
      exec setpriv --reuid="$uid" --regid="$2" --init-groups --reset-env \
        env PATH="$3" XDG_RUNTIME_DIR="/run/user/$uid" SHARPR_FLATPAK_FLOOR_MB=4096 \
        bash build-flatpak.sh
    ' bash "$UID" "$(id -g)" "$PATH" </dev/null >&2
    flatpak build-bundle repo "$incoming/Sharpr.flatpak" io.github.hebbihebb.Sharpr >&2
    cat "$incoming/Sharpr.flatpak"
    ;;
  run)
    echo "Running on $(hostname) in $PWD" >&2
    # The config unit tests open data/gschemas.compiled by path.
    glib-compile-schemas --strict data/
    "$@" </dev/null
    ;;
esac
BASH
)
printf -v remote_command '%q ' systemd-run --user --scope --quiet --expand-environment=no \
  -p MemoryMax=12G -p MemorySwapMax=0 -p CPUQuota=800% -p CPUWeight=25 \
  nice -n 10 bash -c "$remote_script" bash "$key" "$mode" "$commit" "$@"

if [[ $mode != run ]]; then
  partial=$(mktemp -- "${output}.XXXXXXXX")
  trap 'rm -f -- "$partial"' EXIT
  git archive "$commit" | ssh -T -- "$host" "$remote_command" >"$partial"
  if [[ $mode != flatpak ]]; then chmod 755 "$partial"; fi
  mv -fT -- "$partial" "$output"
else
  git ls-files -z --deduplicate --cached --others --exclude-standard |
    while IFS= read -r -d '' path; do
      if [[ -e $path || -L $path ]]; then
        printf '%s\0' "$path"
      fi
    done |
    tar -cf - --null --no-recursion -T - |
    ssh -T -- "$host" "$remote_command"
fi
