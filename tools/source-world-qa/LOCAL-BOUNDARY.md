# Local source-world diagnostic boundary

The normal Rust tests and source build do not require these earlier manual
GPU probes. The five preserved wgpu-renderer examples and two associated
shell scripts are historical qualification entry points, not qualified local
Desktop 2 launchers. Their exact source remains valuable for comparing
captured poses, cameras, material projections and rendering. Do not remove
their old safety checks or recreate a private checkout just to make a smoke
test run.

* `run-standalone-diagnostic.sh` and `run-native-source-clock-diagnostic.sh`
  require specific historical detached worktrees, a revision-stamped example
  with fixed cached binary path, a clean Git revision and a fresh report
  directory. Those paths/checkout assumptions do not apply to this plain
  local source tree. They must be run only against their preserved verified
  historical environment; do not invoke them here.
* `six_camera_diagnostic` and `scene_diagnostic_smoke` require
  `M2M_SIX_CAMERA_OUTPUT` and `M2M_SCENE_DIAGNOSTIC_OUTPUT` respectively, an
  existing empty descendant of the canonical historical report root.
* `rig_frame_smoke` optionally reads `M2M_RIG_SMOKE_OUTPUT` inside the
  original report root; its default and explicit cases deliberately use
  different camera-fitting behavior. `floor_grid_smoke` writes into the
  historical report tree. Neither is authorized as a local source-folder
  output writer.
* `animated_source_world_diagnostic` requires compile-time detached
  `M2M_D1_STANDALONE_REVISION`, matching expected revision, isolated home/runtime
  with the original /tmp private naming checks, a fresh report output, exact
  fixture hashes and independent verification. Its two launch scripts encode
  those earlier private qualification environments.

For a new local GPU acceptance run, build a distinct native diagnostic
launcher with an explicit temporary evidence root, independently verify
source/build identity (LOCAL-SOURCE-MANIFEST.json for this snapshot), isolate
home/runtime, keep the receipt/assertion checks and qualify that runner
separately. Do not claim prior captures were reproduced by normal Cargo
tests. No such replacement or GPU execution is asserted by this note.
