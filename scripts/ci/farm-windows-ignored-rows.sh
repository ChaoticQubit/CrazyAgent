set -euo pipefail
archive=${1:?usage: farm-windows-ignored-rows.sh <archive>}
rows=(
  "crazyagent-host sdk_fs::home_tests::a_home_move_to_another_drive_copies_every_folder_on_windows"
  "crazyagent-kernel-storage fs_home::held::tests::a_new_home_on_another_drive_passes_the_scope_check"
  "crazyagent-kernel-storage fs_home::move_home::tests::a_move_to_another_drive_copies_every_folder_and_leaves_no_staging"
  "crazyagent-kernel-storage fs_home::move_home::tests::a_move_to_another_drive_keeps_the_source_folders_access_list"
)
[ "${RUNNER_OS:-}" = Windows ] || { echo "::error::the second-drive rows run only on Windows, not on RUNNER_OS=${RUNNER_OS:-unset}"; exit 2; }
[ -f "$archive" ] || { echo "::error::no test archive at $archive; the build job for this platform failed"; exit 1; }
workspace=${GITHUB_WORKSPACE:?GITHUB_WORKSPACE is not set}
[ "${NEXTEST_PROFILE:-}" = farm ] || { echo "::error::NEXTEST_PROFILE must be farm, the profile that writes target/nextest/farm/junit.xml"; exit 2; }
junit=target/nextest/farm/junit.xml
filter=""
for row in "${rows[@]}"; do
  filter+="${filter:+ | }(package(=${row% *}) & test(=${row#* }))"
done
echo "filter: $filter"
rm -f "$junit"
status=0
cargo nextest run --archive-file "$archive" --workspace-remap "$workspace" --extract-to "$workspace" --extract-overwrite --run-ignored only --no-tests=fail -E "$filter" || status=$?
for row in "${rows[@]}"; do
  if ! grep -qsF "<testcase name=\"${row#* }\" classname=\"${row% *}\"" "$junit"; then
    echo "::error::this ${row% *} row did not run: ${row#* }"
    [ "$status" -ne 0 ] || status=1
  fi
done
exit "$status"
