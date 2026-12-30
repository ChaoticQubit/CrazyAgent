set -euo pipefail
archive=${1:?usage: farm-rust-shard.sh <archive> <part> <parts>}
part=${2:?usage: farm-rust-shard.sh <archive> <part> <parts>}
parts=${3:?usage: farm-rust-shard.sh <archive> <part> <parts>}
if ! [[ "$part" =~ ^[1-9][0-9]*$ && "$parts" =~ ^[1-9][0-9]*$ ]] || (( part > parts )); then
  echo "::error::shard $part/$parts is no k/N with 1 <= k <= N"
  exit 2
fi
[ -f "$archive" ] || { echo "::error::no test archive at $archive; the build job for this platform failed"; exit 1; }
workspace=${GITHUB_WORKSPACE:?GITHUB_WORKSPACE is not set}
[ "${NEXTEST_PROFILE:-}" = farm ] || { echo "::error::NEXTEST_PROFILE must be farm, the profile that writes target/nextest/farm/junit.xml"; exit 2; }
export CRAZYAGENT_FARM_REAL_STORE=1
run=(cargo nextest run --archive-file "$archive" --workspace-remap "$workspace" --extract-to "$workspace" --extract-overwrite --partition "slice:$part/$parts" --no-tests=warn)
if [ "${RUNNER_OS:-}" = Linux ]; then
  group=/sys/fs/cgroup/crazyagent-rows
  sudo mkdir -p "$group"
  sudo chown "$(id -u)" "$group" "$group/cgroup.procs"
  echo "$$" | sudo tee "$group/cgroup.procs" >/dev/null
  dbus-run-session -- bash -euo pipefail -c 'printf "%s\n" ci-keyring | gnome-keyring-daemon --replace --daemonize --unlock --components=secrets >/dev/null; exec "$@"' farm "${run[@]}"
else
  "${run[@]}"
fi
