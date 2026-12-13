#!/usr/bin/env bash
# Run tools/baseline.py on gigabyte, so the laptop can be used meanwhile.
# See docs/reference/development.md, "Performance Baselines".
set -euo pipefail

usage() {
  echo "Usage: $0 --out .tmp/DIR --binary LABEL=PATH [--binary LABEL=PATH] [--reps N] [--variants LIST]"
  echo 'DIR must be prepared first; build each binary with tools/gigabyte.sh --bench PATH.'
}
fail() { echo "$*" >&2; exit 1; }

host=gigabyte
root=$(git -C "$(dirname -- "${BASH_SOURCE[0]}")" rev-parse --show-toplevel)
out= labels=() paths=() arguments=()
while (($#)); do
  case $1 in
    --help|-h) usage; exit 0 ;;
    --out=*|--binary=*|--reps=*|--variants=*) set -- "${1%%=*}" "${1#*=}" "${@:2}" ;;
  esac
  (($# >= 2)) || { usage >&2; exit 2; }
  case $1 in
    --out) out=$(realpath -- "$2") ;;
    --binary)
      label=${2%%=*}
      [[ $2 == *=* && $label =~ ^[A-Za-z0-9_][A-Za-z0-9._-]*$ ]] || fail "Not LABEL=PATH: $2"
      [[ -f ${2#*=} && -x ${2#*=} ]] || fail "Not a program: ${2#*=}"
      labels+=("$label") paths+=("$(realpath -- "${2#*=}")") ;;
    --reps|--variants) arguments+=("$1" "$2") ;;
    # The other baseline.py options prepare or compare; they run on petabyte.
    *) usage >&2; exit 2 ;;
  esac
  shift 2
done
((${#labels[@]})) && [[ -n $out ]] || { usage >&2; exit 2; }
[[ $root == "$HOME"/* ]] || fail "The checkout must lie in the home folder: $root"
[[ $out == "$root"/.tmp/* && -f $out/plan.json && -f $out/template/primed ]] ||
  fail "$out is not a prepared baseline folder under $root/.tmp"
for path in "${paths[@]}"; do
  [[ $path != "$out"/incoming/* ]] || fail "Keep binaries outside $out/incoming"
done
for label in "${labels[@]}"; do arguments+=(--binary "$label=$out/incoming/$label"); done

# The library's folders, relative to the home folder. Never the home folder
# itself, nor the network mounts in it.
folders=$(python3 - "$out/plan.json" "$HOME" <<'PY'
import json, os, sys
library = json.load(open(sys.argv[1]))['library']
for root in (library['root'], *library.get('extra_roots', [])):
    folder = os.path.relpath(os.path.normpath(root), sys.argv[2])
    if folder == '.' or folder.split('/')[0] in ('..', 'Network') or '\n' in folder:
        raise SystemExit(f'Cannot copy this library folder: {root}')
    print(folder)
PY
)
mapfile -t folders <<<"$folders"

# One session holds the Sharpr job lock from before the copying until the
# benchmark ends. If this script stops early, its input closes and it exits.
remote_script=$(cat <<'BASH'
set -euo pipefail
home=$1 repo=$2; shift 2
[[ $home == "$HOME" ]] || { echo "The home folder here is $HOME, not $home." >&2; exit 1; }
bench="$HOME/build/sharpr-bench/home"
mkdir -p "$HOME/build/sharpr-remote" "$bench"
exec 9>"$HOME/build/sharpr-remote/job.lock"
flock -n 9 || { echo 'A Sharpr job is already running on this host.' >&2; exit 1; }
if pgrep -x cargo >/dev/null || pgrep -x rustc >/dev/null; then
  echo 'Cargo or rustc is running on this host; the numbers would be disturbed.' >&2; exit 1
fi
available=$(awk '/^MemAvailable:/ { print int($2 / 1024) }' /proc/meminfo)
((available >= 16384)) || { echo "Only $available MiB available; 16384 needed." >&2; exit 1; }
echo ready
read -r word && [[ $word == go ]] || exit 1
echo "Running on $(hostname), load $(cut -d' ' -f1-3 /proc/loadavg)"
# Only this process tree sees the private home.
sudo -n unshare --mount --propagation private bash -ec '
  uid=$1 gid=$2 bench=$3 home=$4 repo=$5; shift 5
  mount --bind "$bench" "$home"
  cd "$repo"
  exec setpriv --reuid="$uid" --regid="$gid" --init-groups --reset-env \
    env HOME="$home" LANG=C.UTF-8 XDG_RUNTIME_DIR="/run/user/$uid" \
    DBUS_SESSION_BUS_ADDRESS="unix:path=/run/user/$uid/bus" \
    python3 tools/baseline.py "$@"
' bash "$UID" "$(id -g)" "$bench" "$home" "$repo" "$@" </dev/null 2>&1
echo "Load at the end $(cut -d' ' -f1-3 /proc/loadavg)"
BASH
)
printf -v command '%q ' bash -c "$remote_script" bash "$HOME" "$root" --out "$out" "${arguments[@]}"
coproc SESSION { exec ssh -T -- "$host" "$command"; }
session=$SESSION_PID
exec {from}<&"${SESSION[0]}" {to}>&"${SESSION[1]}"
eval "exec ${SESSION[0]}<&- ${SESSION[1]}>&-"
read -r word <&"$from" && [[ $word == ready ]] || { wait "$session" || exit $?; exit 1; }

# A private home on gigabyte. The run sees it as $HOME, because the library
# index, the plan and the settings name pictures by their full path.
bench=build/sharpr-bench/home
send() { rsync -saR --delete "${@:1:$#-1}" -- "$HOME/./${!#}" "$host:$bench/"; }
rm -rf -- "$out/incoming"
mkdir -p "$out/incoming"
for i in "${!labels[@]}"; do cp -- "${paths[i]}" "$out/incoming/${labels[i]}"; done

echo "Copying the library's pictures and benchmark data to $host" >&2
images=(--include='*/')
for kind in jpg jpeg jxl png gif webp tiff tif bmp ico avif heic heif; do
  images+=(--include="*.$(sed 's/./[\L&\U&]/g' <<<"$kind")")  # any case
done
images+=(--exclude='*' --prune-empty-dirs)
for folder in "${folders[@]}"; do send "${images[@]}" "$folder"; done
for folder in "$HOME"/.local/share/{sharpr-models,icons,fonts}; do
  [[ ! -d $folder ]] || send "${folder#"$HOME"/}"
done
for folder in "$root"/tools "$root"/sharpr/data; do send "${folder#"$HOME"/}"; done
send --exclude=/"${out#"$HOME"/}"/runs "${out#"$HOME"/}"

echo go >&"$to"
exec {to}>&-
cat <&"$from"
status=0
wait "$session" || status=$?
# A run that stopped early may have no reports to fetch.
mkdir -p "$out/runs"
rsync -sa --exclude=state "$host:$bench/${out#"$HOME"/}/runs/" "$out/runs/" ||
  { echo 'Could not fetch the reports.' >&2; ((status)) || status=1; }
exit "$status"
