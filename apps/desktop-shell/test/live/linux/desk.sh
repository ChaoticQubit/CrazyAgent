# Runs a program at a desk of its own on a GitHub-hosted Ubuntu: a screen, a session bus, an
# unlocked key store, a home that holds only the wish for a still screen, and a control group the
# user may divide, as a login gives one. Inputs: the system, "x11" for Xvfb with openbox or "sway",
# the folder for what is kept, and the program with its arguments. Output: the program's exit code.
set -euo pipefail
[ "${RUNNER_ENVIRONMENT:-}" = github-hosted ] || { echo "desk.sh takes rights with sudo and runs only on a GitHub-hosted runner" >&2; exit 1; }
system=$1 kept=$2
shift 2
mkdir -p "$kept"

here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
tools=$(mktemp -d)
flags=(-std=gnu11 -D_GNU_SOURCE -O2)
if [ "$system" = x11 ]; then
  gcc "${flags[@]}" -o "$tools/eyes" "$here/eyes.c" -lXtst -lX11
else
  gcc "${flags[@]}" -o "$tools/hand" "$here/hand.c" -lwayland-client
fi

group=/sys/fs/cgroup/ca-live-$$
sudo mkdir "$group"
sudo chown "$(id -u):$(id -g)" "$group" "$group/cgroup.procs" "$group/cgroup.subtree_control"
mkdir "$group/desk" "$group/app"
echo $$ | sudo tee "$group/desk/cgroup.procs" >/dev/null

runtime=/run/user/$(id -u)
[ -d "$runtime" ] || sudo install -d -m 700 -o "$(id -u)" -g "$(id -g)" "$runtime"
home=$(mktemp -d "$HOME/ca-XXXXXX")
export HOME="$home" XDG_RUNTIME_DIR="$runtime" LANG=C.UTF-8 GSETTINGS_BACKEND=memory
export CA_DESK="$system" CA_KEPT="$kept" CA_GROUP="$group/app" CA_TOOLS="$tools"
mkdir -p "$home/.config/gtk-3.0"
printf '%s\n' '[Settings]' gtk-cursor-blink=false gtk-enable-animations=false >"$home/.config/gtk-3.0/settings.ini"
unset DISPLAY WAYLAND_DISPLAY SWAYSOCK XDG_CONFIG_HOME XDG_DATA_HOME XDG_STATE_HOME XDG_CACHE_HOME NO_AT_BRIDGE
unset CARGO_HOME RUSTUP_HOME GITHUB_TOKEN ACTIONS_RUNTIME_TOKEN

started=()
trap 'kill "${started[@]}" 2>/dev/null || true' EXIT
wait_for() {
  for _ in $(seq 150); do { [ -s "$1" ] || [ -S "$1" ]; } && return 0; sleep 0.2; done
  echo "::error::$system never made $1"
  tail -n 40 "$kept/$system.log"
  exit 1
}
case "$system" in
  x11)
    rm -f /tmp/.X11-unix/X97
    Xvfb :97 -screen 0 1400x1000x24 -nolisten tcp >"$kept/x11.log" 2>&1 &
    started+=($!)
    wait_for /tmp/.X11-unix/X97
    export DISPLAY=:97
    openbox >"$kept/openbox.log" 2>&1 &
    started+=($!)
    ;;
  sway)
    printf '%s\n' 'output HEADLESS-1 resolution 1400x1000' 'xwayland disable' 'focus_follows_mouse no' "exec printenv WAYLAND_DISPLAY > $home/wayland" >"$home/sway.conf"
    WLR_BACKENDS=headless WLR_LIBINPUT_NO_DEVICES=1 WLR_RENDERER=pixman sway --config "$home/sway.conf" >"$kept/sway.log" 2>&1 &
    started+=($!)
    SWAYSOCK=$runtime/sway-ipc.$(id -u).$!.sock
    wait_for "$SWAYSOCK"
    wait_for "$home/wayland"
    WAYLAND_DISPLAY=$(cat "$home/wayland")
    export SWAYSOCK WAYLAND_DISPLAY
    ;;
  *) echo "no desk named $system" >&2; exit 1 ;;
esac
dbus-run-session -- bash -euo pipefail -c 'printf "%s\n" ci-keyring | gnome-keyring-daemon --replace --daemonize --unlock --components=secrets >/dev/null; "$@"' desk "$@"
