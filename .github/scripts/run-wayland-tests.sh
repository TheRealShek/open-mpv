#!/usr/bin/env bash
set -euo pipefail

HEADLESS=0
INCLUDE_STRESS=0
for arg in "$@"; do
  case "$arg" in
    --headless) HEADLESS=1 ;;
    --include-stress) INCLUDE_STRESS=1 ;;
    *)
      echo "Usage: $0 [--headless] [--include-stress]" >&2
      exit 2
      ;;
  esac
done

WORK_DIR=$(mktemp -d "${TMPDIR:-/tmp}/kina-wayland-tests.XXXXXX")
WESTON_PID=""
TIMER_PIDS=()

cleanup() {
  local pid
  for pid in "${TIMER_PIDS[@]}"; do
    kill "$pid" 2>/dev/null || true
    wait "$pid" 2>/dev/null || true
  done
  if [ -n "$WESTON_PID" ]; then
    kill "$WESTON_PID" 2>/dev/null || true
    wait "$WESTON_PID" 2>/dev/null || true
  fi
  rm -rf "$WORK_DIR"
}
trap cleanup EXIT

if [ "$HEADLESS" -eq 1 ]; then
  export XDG_RUNTIME_DIR="${XDG_RUNTIME_DIR:-$WORK_DIR/runtime}"
  mkdir -p "$XDG_RUNTIME_DIR"
  chmod 700 "$XDG_RUNTIME_DIR"
  SOCKET="wayland-kina-$$"
  weston --backend=headless --socket="$SOCKET" --width=1600 --height=900 \
    >"$WORK_DIR/weston.log" 2>&1 &
  WESTON_PID=$!

  for _ in $(seq 1 50); do
    if [ -S "$XDG_RUNTIME_DIR/$SOCKET" ]; then
      break
    fi
    sleep 0.1
  done
  if [ ! -S "$XDG_RUNTIME_DIR/$SOCKET" ]; then
    echo "error: headless weston did not create socket $XDG_RUNTIME_DIR/$SOCKET" >&2
    cat "$WORK_DIR/weston.log" >&2 || true
    exit 1
  fi
  export WAYLAND_DISPLAY="$SOCKET"
  export GDK_BACKEND=wayland
fi

# Generate small deterministic image fixtures (3 JPEGs) for transition tests.
IMG_DIR="$WORK_DIR/images"
mkdir -p "$IMG_DIR"
magick -size 640x480 xc:steelblue "$IMG_DIR/01.jpg"
magick -size 640x480 xc:seagreen "$IMG_DIR/02.jpg"
magick -size 640x480 xc:tomato "$IMG_DIR/03.jpg"
export KINA_TRANSITION_IMAGES="$IMG_DIR"

# Generate a 12-second free-codec video fixture with frequent keyframes so
# duration and seek tests work reliably under software decoding.
VIDEO_PATH="$WORK_DIR/transition.webm"
if command -v gst-launch-1.0 >/dev/null 2>&1; then
  gst-launch-1.0 -q \
    videotestsrc num-buffers=120 ! \
    video/x-raw,width=320,height=240,framerate=10/1 ! \
    vp8enc deadline=1 keyframe-max-dist=10 ! webmmux ! \
    filesink location="$VIDEO_PATH" || rm -f "$VIDEO_PATH"
fi
if [ ! -s "$VIDEO_PATH" ] && command -v ffmpeg >/dev/null 2>&1; then
  ffmpeg -y -loglevel error \
    -f lavfi -i testsrc=duration=12:size=320x240:rate=10 \
    -c:v libvpx -g 10 -b:v 400k "$VIDEO_PATH"
fi
if [ ! -s "$VIDEO_PATH" ]; then
  echo "error: could not generate transition video fixture (need gst-launch-1.0+vp8enc or ffmpeg)" >&2
  exit 1
fi
export KINA_TRANSITION_VIDEO="$VIDEO_PATH"

# Both spend most of their time waiting on timers without mapping a window.
TIMER_TESTS=(
  player::tests::real_pipeline_seeks_rates_missing_completion_and_cleanup
  window::decode_tests::svg_zoom_requests_are_bounded_and_superseded_results_never_display
)
TESTS=(
  viewer::tests::pan_feedback_tracks_geometry_and_media_lifecycle
  window::assembly::tests::bundled_icons_render_monochrome_across_themes_and_scales
  window::tests::middle_button_moves_window_and_click_toggles_only_on_release
  window::tests::subtitle_failure_clears_video_controls_and_idle_inhibition
  player::tests::gtk_sink_survives_subtitle_rebuild_and_recovery
  window::decode_tests::accessible_controls_follow_focus_modes_and_configured_help
  window::decode_tests::background_presentation_never_shows_an_unpresented_window
  window::decode_tests::content_events_reject_late_successes_and_coalesce_refresh
  window::decode_tests::cross_folder_rename_and_late_save_keep_snapshot_until_navigation
  window::decode_tests::delayed_navigation_never_trashes_the_loading_destination
  window::decode_tests::deliberate_open_presents_once_before_delayed_results
  window::decode_tests::external_image_edits_refresh_current_and_cached_contents
  window::decode_tests::external_moves_retain_one_static_image_and_disable_source_actions
  window::decode_tests::failed_video_trash_recovers_controls_without_touching_newer_media
  window::decode_tests::file_open_holds_early_frames_until_selection_and_discards_invalidations
  window::decode_tests::folder_cleanup_rejects_late_decodes_and_preserves_operations
  window::decode_tests::folder_replacement_releases_cached_images
  window::decode_tests::pending_rename_survives_deletion_and_a_second_rename
  window::decode_tests::prefetch_budget_never_blocks_a_foreground_decode
  window::decode_tests::rapid_navigation_bounds_slow_decodes
  window::decode_tests::refused_seek_shows_feedback_and_reconciles_transport
  window::decode_tests::removal_during_background_refresh_retains_the_displayed_static_pixels
  window::decode_tests::renamed_image_waits_for_metadata_before_reloading
  window::decode_tests::repeated_image_video_transitions_keep_gtk_responsive
)

if [ "$INCLUDE_STRESS" -eq 1 ]; then
  export KINA_STRESS_DIR="${KINA_STRESS_DIR:-$IMG_DIR}"
  # Timing-sensitive, memory-PSS, and non-root-only tests run opt-in.
  TESTS+=(
    window::tests::subtitle_drop_validation_and_lifecycle
    window::decode_tests::failed_video_trash_restores_real_pipeline_position_and_state
    window::decode_tests::cached_navigation_presentation_latency
    window::decode_tests::large_folder_open_stays_responsive_and_latest_request_wins
    window::decode_tests::rotate_save_and_trash_undo_reload_after_cache_cleanup
    window::decode_tests::high_precision_navigation_evicts_neighbors_and_settles_pss
    window::decode_tests::sustained_real_decodes
  )
fi

# Build once and keep each GTK test in its own process.
TEST_BIN=$(cargo test --locked --no-run --message-format=json \
  | python3 -c '
import json, sys
for line in sys.stdin:
    try:
        msg = json.loads(line)
    except json.JSONDecodeError:
        continue
    if msg.get("reason") == "compiler-artifact" and msg.get("profile", {}).get("test") and msg.get("executable"):
        print(msg["executable"])
        break
')
if [ -z "$TEST_BIN" ] || [ ! -x "$TEST_BIN" ]; then
  echo "error: could not locate compiled test binary" >&2
  exit 1
fi

FAILED=()
for test_name in "${TIMER_TESTS[@]}" "${TESTS[@]}"; do
  echo "==> Running $test_name"
  command=(timeout 60 "$TEST_BIN" --ignored --exact "$test_name" --test-threads=1)
  if (( HEADLESS && ! INCLUDE_STRESS && ${#TIMER_PIDS[@]} < ${#TIMER_TESTS[@]} )); then
    "${command[@]}" > "$WORK_DIR/$test_name.log" 2>&1 &
    TIMER_PIDS+=("$!")
  elif ! "${command[@]}"; then
    FAILED+=("$test_name")
  fi
done

for index in "${!TIMER_PIDS[@]}"; do
  test_name=${TIMER_TESTS[index]}
  if ! wait "${TIMER_PIDS[index]}"; then
    FAILED+=("$test_name")
  fi
  unset 'TIMER_PIDS[index]'
  cat "$WORK_DIR/$test_name.log"
done

PASSED=$(( ${#TIMER_TESTS[@]} + ${#TESTS[@]} - ${#FAILED[@]} ))
echo ""
echo "Wayland ignored test summary: $PASSED passed, ${#FAILED[@]} failed"
if [ "${#FAILED[@]}" -gt 0 ]; then
  printf '  FAILED: %s\n' "${FAILED[@]}" >&2
  exit 1
fi
