# Historical build workflows

These files preserve the exact previous GitHub Actions definitions for the Tauri
desktop and opt-in native wgpu renderer compile checks. They are in a
documentation directory intentionally: they are **not executable Actions
workflows** and do not establish native GTK4 platform or package support.

The archived release workflow writes draft release assets if activated.
Do not relocate it into the active workflow directory or run it as a
publication route. A future native CI and release workflow must be qualified
and authorized independently. This archive is not release approval.


## Historical local packaging entry points

The former Tauri build, installer, launchers, frontend and private QA scripts are separately archived, not shipped here. The historical CI definitions above are retained byte-exact only as documentary evidence. The two native Cargo manifests and current source-only gates are documented in the [main README](../../README.md). Historical regression requires the archived reference source; a clean clone does not contain it. Do not revive the old installer or release workflow. The root native:install command explicitly refuses until native packaging qualification is complete.
