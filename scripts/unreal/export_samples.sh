#!/bin/sh
# Export Unreal Engine sample assets (the UE5 mannequin, its animations, LevelPrototyping
# meshes and a small level) as FBX and glTF, headless, into target/unreal/out, for
# checking the importers against real Unreal output:
#
#     scripts/unreal/export_samples.sh [UE_ROOT]   # default ~/UnrealEngine
#
# Everything lands under target/unreal (a throwaway project, UE's user directories via
# HOME, its DerivedDataCache). Epic's content is under the Unreal Engine EULA: never
# commit it. No window opens (-RenderOffScreen, no DISPLAY).
set -eu
UE=${1:-$HOME/UnrealEngine}
REPO=$(cd "$(dirname "$0")/../.." && pwd)
U=$REPO/target/unreal
P=$U/Proj
R=$UE/Templates/TemplateResources/High
mkdir -p "$P/Content/Characters" "$U/home" "$U/out"
[ -d "$P/Content/Characters/Mannequins" ] || cp -r "$R/Characters/Content/Mannequins" "$P/Content/Characters/"
[ -d "$P/Content/LevelPrototyping" ] || cp -r "$R/LevelPrototyping/Content" "$P/Content/LevelPrototyping"
# The level is built afresh each run.
rm -f "$P/Content/MMRoom.umap"
rm -rf "$P/Content/__ExternalActors__/MMRoom" "$P/Content/__ExternalObjects__/MMRoom"
cat > "$P/Proj.uproject" <<'J'
{
	"FileVersion": 3,
	"EngineAssociation": "",
	"Description": "Throwaway project for 3dmm-rs import checks",
	"Plugins": [
		{ "Name": "PythonScriptPlugin", "Enabled": true },
		{ "Name": "EditorScriptingUtilities", "Enabled": true },
		{ "Name": "GLTFExporter", "Enabled": true }
	]
}
J
# No crash reports or usage data sent to Epic from these throwaway runs.
mkdir -p "$P/Config"
cat > "$P/Config/DefaultEditorSettings.ini" <<'J'
[/Script/UnrealEd.CrashReportsPrivacySettings]
bSendUnattendedBugReports=False
[/Script/UnrealEd.AnalyticsPrivacySettings]
bSendUsageData=False
J
cat > "$P/Config/DefaultEngine.ini" <<'J'
[CrashReportClient]
bAgreeToCrashUpload=false
bImplicitSend=false
DataRouterUrl=""
[Analytics]
bSendUsageData=False
J
# UE 5.8 crashes while shutting down (see below): no core dump (150-650 MB each, kept by
# systemd-coredump under /var/lib/systemd/coredump, which only root can delete).
# shellcheck disable=SC3045 # dash, bash and busybox sh all have it
ulimit -c 0
# Skeletal mesh export needs a skinned mesh's render object, which neither a commandlet
# nor -nullrhi creates: run the editor itself, rendering off screen (no window, no
# display), and let the script quit it.
env -u DISPLAY -u WAYLAND_DISPLAY \
    HOME="$U/home" XDG_CONFIG_HOME="$U/home/.config" XDG_DATA_HOME="$U/home/.local/share" \
    MM_UE_OUT="$U/out" MM_UE_QUIT=1 \
    "$UE/Engine/Binaries/Linux/UnrealEditor-Cmd" "$P/Proj.uproject" \
    -ExecutePythonScript="$REPO/scripts/unreal/export_samples.py" \
    -RenderOffScreen -unattended -nosplash -nopause -NoSound -ddc=NoShared -stdout -FullStdOutLogOutput \
    > "$U/export.log" 2>&1 &
pid=$!
wait "$pid" || true
# What the editor leaves in /tmp whatever TMPDIR says: its Zen server's startup marker
# and its lock file.
rm -f "/tmp/Zen_${pid}_Startup" /tmp/UnrealEditor-Cmd
# UE 5.8 may crash while shutting down after the script finished; judge by the log.
grep -a MMEXPORT "$U/export.log" | sed 's/.*MMEXPORT /  /'
grep -aq "MMEXPORT done" "$U/export.log" || { tail -40 "$U/export.log"; exit 1; }
